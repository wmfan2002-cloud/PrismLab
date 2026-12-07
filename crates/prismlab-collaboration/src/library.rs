//! Skills and MCP servers an Agent reaches on demand through the Lab's own
//! tools, instead of every Agent session loading all of them.
//!
//! The host supplies the index (what ships with PrismLab plus what the user
//! saved and allowed) and the content. This module is the selection point:
//! it ranks the index against a query or a task, decides what a dispatch
//! names for its executor, and renders what the Agent is told. An Agent first
//! sees one line per entry and asks for a body only when its task needs it.
//! Nothing here changes an Agent's native configuration.

use std::collections::{BTreeMap, BTreeSet};

use ring::digest::{SHA256, digest};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{CollaborationError as E, ProjectController, WorkerAssignment};
use prismlab_application::Requirements;

/// One Skill or MCP server Agents may ask for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LibraryEntry {
    pub id: String,
    /// `skill` or `mcp`.
    pub kind: String,
    pub name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// `builtin` (shipped with PrismLab) or `saved` (the user's library).
    pub source: String,
    /// Exact resource revision, when it is a saved library item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub metadata: LibraryMetadata,
}

/// Task-specific routing hints. Existing saved resources keep description-based
/// matching until their provider supplies these optional hints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct LibraryMetadata {
    #[serde(default)]
    pub task_types: Vec<String>,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub deliverables: Vec<String>,
    #[serde(default)]
    pub exclusions: Vec<String>,
    /// Exact IDs of companion Skills required by this method.
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default = "default_automatic")]
    pub automatic: bool,
    /// Shared method family across packs (e.g. `"literature-search"`,
    /// `"paper-review"`) used to deduplicate overlapping automatic candidates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method_group: Option<String>,
    /// Optional language tag (`"zh"` or `"en"`) for language-matched
    /// tie-breaking inside a shared `method_group`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Optional data-flow note inherited from a matched built-in MCP template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_flow: Option<String>,
    /// Optional runtime/prerequisite note inherited from a matched built-in MCP template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires: Option<String>,
}

fn default_automatic() -> bool {
    true
}

impl Default for LibraryMetadata {
    fn default() -> Self {
        Self {
            task_types: Vec::new(),
            triggers: Vec::new(),
            deliverables: Vec::new(),
            exclusions: Vec::new(),
            dependencies: Vec::new(),
            automatic: true,
            method_group: None,
            language: None,
            data_flow: None,
            requires: None,
        }
    }
}

/// One file of a Skill, as text, with what else the Skill contains.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillText {
    pub name: String,
    /// Exact saved-resource revision; built-ins use the application version.
    pub version: Option<String>,
    /// The file returned, relative to the Skill's folder.
    pub file: String,
    pub text: String,
    /// Every file of the Skill, relative to its folder.
    pub files: Vec<String>,
    /// Where the Skill's folder exists on this machine, when it does.
    pub directory: Option<String>,
    /// Licence and origin of a third-party Skill, shown with its body.
    pub attribution: Option<String>,
}

/// Bytes of a Fine-mode call's arguments shown in full before switching to a
/// redacted/truncated high-risk preview; the user still decides whether to allow.
const MCP_APPROVAL_ARGUMENTS: usize = 3000;
/// Bytes of an approved call's result delivered as a message.
const MCP_APPROVED_RESULT: usize = 12_000;
/// Entries a search returns.
const SEARCH_RESULTS: usize = 10;
/// Entries Lab suggests on its own for a task whose coordinator named none.
const SUGGESTIONS: usize = 3;
/// A suggestion needs this many distinct pieces of the task's goal in the
/// entry's title, or one telling piece there (`Evidence`). Search has no
/// such floor.
const SUGGESTION_TITLED: usize = 2;
/// Characters of a description shown in a list line.
const LINE_DESCRIPTION: usize = 160;
/// Bytes of a Skill file returned by one call. Agents bound the size of a
/// tool result; the rest is read with `offset`.
const SKILL_PAGE: usize = 40_000;
/// Hard transport/validation ceiling for one coordinator call. This is not
/// the automatic routing quota; ordinary automatic routing is context-budgeted.
pub(crate) const MAX_DISPATCH_RESOURCE_IDS: usize = 256;
pub(crate) const MAX_RESOURCE_REASON_BYTES: usize = 2048;
/// The durable native input message boundary enforced by ConversationStore.
/// It applies to the complete routed input, not to Skill bodies as a quota.
const MAX_ROUTING_INPUT_BYTES: usize = 1024 * 1024;
/// A conservative starter allowance only when the model window is unknown.
/// It is an estimate for optional methods, never a claimed context-window size.
const UNKNOWN_CONTEXT_STARTER_TOKENS: u64 = 4_096;
const UNKNOWN_CONTEXT_CORE_TOKENS: u64 = 2_048;

fn cjk(character: char) -> bool {
    matches!(character, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

fn resource_routing_snapshot_id(run_id: &str) -> String {
    // This key is durable and must remain stable across standard-library
    // implementations and process restarts. Run IDs are already unique.
    format!("resource-routing-{run_id}")
}

/// Stable, deliberately rough estimate when a runtime tokenizer is not
/// available: four ASCII characters per token and one non-ASCII scalar per
/// token. Actual model-window reports remain the source of the budget.
fn estimate_tokens(text: &str) -> u64 {
    let mut total = 0u64;
    let mut ascii = 0u64;
    for character in text.chars() {
        if character.is_ascii() {
            ascii = ascii.saturating_add(1);
        } else {
            total = total.saturating_add(ascii.saturating_add(3) / 4);
            ascii = 0;
            total = total.saturating_add(1);
        }
    }
    total.saturating_add(ascii.saturating_add(3) / 4)
}

fn skill_page(text: &str, offset: usize, version: &str) -> String {
    let boundary = |mut at: usize| {
        at = at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let start = boundary(offset);
    let end = boundary(start.saturating_add(SKILL_PAGE));
    let mut body = format!("[冻结版本 {version}]\n{}", &text[start..end]);
    if end < text.len() {
        body.push_str(&format!(
            "\n\n[未完：冻结正文共 {} 字节，继续读取时传 offset={end}。]",
            text.len()
        ));
    }
    body
}

fn routing_message(snapshot: &ResourceRoutingSnapshot) -> Result<Value, E> {
    let mut message = serde_json::to_value(&snapshot.record).map_err(|_| E::InvalidInput)?;
    let object = message.as_object_mut().ok_or(E::CorruptStore)?;
    object.insert("kind".into(), json!("resource_routing"));
    object.insert("version".into(), json!(1));
    // Bodies are private to the Run and not shown in the routing status UI.
    object.insert("injections".into(), json!(snapshot.injections));
    Ok(message)
}

/// Enforce only the existing durable-message boundary. If the complete JSON
/// receipt and bodies exceed it, defer the lowest-ranked injected Skills one
/// at a time and leave the reason visible in the frozen receipt.
fn fit_routing_message(snapshot: &mut ResourceRoutingSnapshot) -> Result<(), E> {
    loop {
        let text =
            serde_json::to_string(&routing_message(snapshot)?).map_err(|_| E::InvalidInput)?;
        if text.len() <= MAX_ROUTING_INPUT_BYTES {
            return Ok(());
        }
        let Some(injection) = snapshot.injections.pop() else {
            return Err(E::InvalidInput);
        };
        if let Some(resource) = snapshot
            .record
            .resources
            .iter_mut()
            .find(|resource| resource.id == injection.id)
        {
            resource.status = "deferred".into();
            resource.content_digest = None;
            resource.content_bytes = None;
            resource.selection_feasible = resource.on_demand_available;
            resource.detail = Some(skill_deferral_detail(
                "完整 Skill 正文与运行清单超出单条派发消息的 1 MiB 持久化容量；正文未截断。",
                resource.on_demand_available,
            ));
        }
    }
}

fn skill_deferral_detail(reason: &str, on_demand_available: Option<bool>) -> String {
    match on_demand_available {
        Some(false) => {
            format!("{reason} 当前执行器无 `lab_skill` 按需读取通道；本项未内联完整正文。")
        }
        Some(true) => format!("{reason} 可通过 lab_skill 按冻结版本请求读取。"),
        None => reason.into(),
    }
}

/// A text cut for matching: lower-case words of two or more letters or
/// digits, every pair of adjacent CJK characters, and a break where a run of
/// CJK characters ends. Words that say nothing about a subject are left out.
enum Token {
    Word(String),
    Pair(String),
    Break,
}

fn tokens(text: &str) -> Vec<Token> {
    const COMMON: [&str; 28] = [
        "the", "and", "for", "with", "use", "when", "this", "that", "from", "into", "your", "you",
        "are", "not", "any", "all", "can", "user", "users", "skill", "skills", "task", "tasks",
        "file", "files", "of", "to", "in",
    ];
    let mut found = vec![];
    let mut word = String::new();
    let mut previous = None;
    for character in text.chars().chain([' ']) {
        if character.is_ascii_alphanumeric() {
            word.push(character.to_ascii_lowercase());
        } else {
            if word.len() >= 2 && !COMMON.contains(&word.as_str()) {
                found.push(Token::Word(std::mem::take(&mut word)));
            }
            word.clear();
        }
        if cjk(character) {
            if let Some(previous) = previous {
                found.push(Token::Pair(format!("{previous}{character}")));
            }
            previous = Some(character);
        } else if previous.take().is_some() {
            found.push(Token::Break);
        }
    }
    found
}

/// The search terms of a text: its words and CJK pairs.
fn terms(text: &str) -> BTreeSet<String> {
    tokens(text)
        .into_iter()
        .filter_map(|token| match token {
            Token::Word(term) | Token::Pair(term) => Some(term),
            Token::Break => None,
        })
        .collect()
}

/// `brief` without what reads as a file name, a path, a version or a flag
/// (`sample.txt`, `docs/design.html`, `--top`). Their words name things the
/// task touches, not what kind of work it is, and an entry that happens to
/// share one is no answer to the task.
fn prose(brief: &str) -> String {
    let mut text = String::with_capacity(brief.len());
    let mut run = String::new();
    for character in brief.chars().chain([' ']) {
        if character.is_ascii_alphanumeric() || matches!(character, '.' | '/' | '\\' | '-' | '_') {
            run.push(character);
            continue;
        }
        let inner = run.trim_matches(['.', '-', '_']);
        if run.starts_with('-') || inner.contains(['.', '/', '\\']) {
            text.push(' ');
        } else {
            text.push_str(&run);
        }
        run.clear();
        text.push(character);
    }
    text
}

/// How much of `brief` an entry answers, as distinct pieces: each word found,
/// and each stretch of CJK characters whose adjacent pairs are all found, so
/// that a four-character phrase is one piece and not three pairs.
fn pieces(brief: &str, title: &BTreeSet<String>, rest: &BTreeSet<String>) -> Evidence {
    let mut found: BTreeMap<String, bool> = BTreeMap::new();
    let mut stretch: Option<(String, bool)> = None;
    for token in tokens(&prose(brief)) {
        let pair = match token {
            Token::Word(word) => {
                if title.contains(&word) || rest.contains(&word) {
                    *found.entry(word.clone()).or_default() |= title.contains(&word);
                }
                continue;
            }
            Token::Pair(pair) if title.contains(&pair) || rest.contains(&pair) => Some(pair),
            Token::Pair(_) | Token::Break => None,
        };
        match (pair, &mut stretch) {
            (Some(pair), Some((text, titled))) => {
                text.extend(pair.chars().skip(1));
                *titled |= title.contains(&pair);
            }
            (Some(pair), None) => {
                let titled = title.contains(&pair);
                stretch = Some((pair, titled));
            }
            (None, _) => {
                if let Some((text, titled)) = stretch.take() {
                    *found.entry(text).or_default() |= titled;
                }
            }
        }
    }
    if let Some((text, titled)) = stretch {
        *found.entry(text).or_default() |= titled;
    }
    let titled = || {
        found
            .iter()
            .filter(|(_, titled)| **titled)
            .map(|(piece, _)| piece)
    };
    Evidence {
        all: found.len(),
        titled: titled().count(),
        telling: titled().any(|piece| match piece.is_ascii() {
            true => piece.len() >= 4,
            false => piece.chars().count() >= 3,
        }),
        decisive: titled().any(|piece| !piece.is_ascii() && piece.chars().count() >= 4),
        matched: found.keys().cloned().collect(),
    }
}

/// What of a task's goal an entry answers.
struct Evidence {
    /// Distinct pieces found in the entry.
    all: usize,
    /// How many of them touch its title.
    titled: usize,
    /// One of those is more than a common two-character word: a word of
    /// four letters or more, or three or more CJK characters in a row.
    telling: bool,
    /// One of those is a phrase of four or more CJK characters.
    decisive: bool,
    /// Distinct task phrases this entry actually covers.
    matched: BTreeSet<String>,
}

impl Evidence {
    /// A two-character word shared with a title ("文件", "测试") is shared
    /// with half of all tasks; alone it suggests nothing.
    fn suggests(&self) -> bool {
        self.titled >= SUGGESTION_TITLED || self.decisive || (self.telling && self.all >= 2)
    }
}

fn line(entry: &LibraryEntry) -> Value {
    let mut description = entry
        .description
        .chars()
        .take(LINE_DESCRIPTION)
        .collect::<String>();
    if entry.description.chars().count() > LINE_DESCRIPTION {
        description.push('…');
    }
    json!({
        "id": entry.id,
        "kind": entry.kind,
        "name": entry.name,
        "description": description,
        "category": entry.category,
        "source": entry.source,
        "version": entry.version,
        "metadata": entry.metadata,
    })
}

/// One entry with the terms of its title, its category and its description.
struct Indexed {
    entry: LibraryEntry,
    title: BTreeSet<String>,
    category: BTreeSet<String>,
    description: BTreeSet<String>,
    hints: BTreeSet<String>,
}

fn metadata_terms(metadata: &LibraryMetadata) -> BTreeSet<String> {
    terms(
        &metadata
            .task_types
            .iter()
            .chain(&metadata.triggers)
            .chain(&metadata.deliverables)
            .cloned()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Literal phrases keep a product name or a negative request from being
/// mistaken for a bag of broadly related words. ASCII phrases have word edges.
fn phrase_matches(text: &str, phrase: &str) -> bool {
    let text = text.to_lowercase();
    let phrase = phrase.trim().to_lowercase();
    if phrase.is_empty() {
        return false;
    }
    text.match_indices(&phrase).any(|(start, matched)| {
        let before = text[..start].chars().next_back();
        let after = text[start + matched.len()..].chars().next();
        (!phrase.starts_with(|c: char| c.is_ascii_alphanumeric())
            || before.is_none_or(|c| !c.is_ascii_alphanumeric()))
            && (!phrase.ends_with(|c: char| c.is_ascii_alphanumeric())
                || after.is_none_or(|c| !c.is_ascii_alphanumeric()))
    })
}

/// Infer the primary prompt language (`"zh"` or `"en"`) from a task brief,
/// ignoring PrismLab's fixed Chinese section labels so English briefs are not
/// skewed toward Chinese.
fn prompt_language(brief: &str) -> Option<&'static str> {
    let stripped = brief
        .replace("工作范围：", " ")
        .replace("交付物：", " ")
        .replace("完成标准：", " ");
    let lower = stripped.to_lowercase();
    if lower.contains("英文")
        || lower.contains("英语")
        || phrase_matches(&stripped, "in english")
        || phrase_matches(&stripped, "english paper")
        || phrase_matches(&stripped, "english manuscript")
    {
        return Some("en");
    }
    if lower.contains("中文")
        || phrase_matches(&stripped, "in chinese")
        || phrase_matches(&stripped, "chinese paper")
        || phrase_matches(&stripped, "chinese manuscript")
    {
        return Some("zh");
    }
    let mut cjk_chars = 0usize;
    let mut ascii_words = 0usize;
    let mut in_ascii = false;
    for ch in stripped.chars() {
        if cjk(ch) {
            cjk_chars += 1;
            in_ascii = false;
        } else if ch.is_ascii_alphabetic() {
            if !in_ascii {
                ascii_words += 1;
                in_ascii = true;
            }
        } else {
            in_ascii = false;
        }
    }
    if cjk_chars >= 4 && cjk_chars * 2 >= ascii_words {
        Some("zh")
    } else if cjk_chars == 0 && ascii_words > 0 {
        Some("en")
    } else if cjk_chars > 0 {
        Some("zh")
    } else {
        None
    }
}

fn language_priority(entry: &LibraryEntry, prompt_lang: Option<&str>) -> u8 {
    match (prompt_lang, entry.metadata.language.as_deref()) {
        (Some(wanted), Some(lang)) if lang.eq_ignore_ascii_case(wanted) => 2,
        (_, None) => 1,
        (None, Some(_)) => 1,
        (Some(_), Some(_)) => 0,
    }
}

/// The index with each entry's terms, ranked against queries.
pub(crate) struct Router {
    entries: Vec<Indexed>,
    /// In how many entries each term occurs.
    spread: BTreeMap<String, usize>,
}

impl Router {
    pub(crate) fn new(entries: Vec<LibraryEntry>) -> Self {
        let entries = entries
            .into_iter()
            .map(|entry| Indexed {
                title: terms(&entry.name),
                category: terms(entry.category.as_deref().unwrap_or("")),
                description: terms(&entry.description),
                hints: metadata_terms(&entry.metadata),
                entry,
            })
            .collect::<Vec<_>>();
        let mut spread = BTreeMap::new();
        for indexed in &entries {
            let all: BTreeSet<&String> = indexed
                .title
                .iter()
                .chain(&indexed.category)
                .chain(&indexed.description)
                .chain(&indexed.hints)
                .collect();
            for term in all {
                *spread.entry(term.clone()).or_default() += 1;
            }
        }
        Self { entries, spread }
    }

    /// Entries that share terms with `query`, best first. A term found in
    /// few entries counts for more; a term in the title or the category
    /// counts three times a term in the description.
    fn ranked(&self, query: &str, kind: Option<&str>) -> Vec<(&Indexed, f64)> {
        let wanted = terms(query);
        let total = self.entries.len() as f64;
        let mut ranked = self
            .entries
            .iter()
            .filter(|indexed| kind.is_none_or(|kind| indexed.entry.kind == kind))
            .filter_map(|indexed| {
                let mut score = 0.0;
                for term in &wanted {
                    let weight = if indexed.hints.contains(term) {
                        4.0
                    } else if indexed.title.contains(term) || indexed.category.contains(term) {
                        3.0
                    } else if indexed.description.contains(term) {
                        1.0
                    } else {
                        continue;
                    };
                    let spread = self.spread.get(term).copied().unwrap_or(1) as f64;
                    score += weight * (1.0 + total / spread).ln();
                }
                (score > 0.0).then_some((indexed, score))
            })
            .collect::<Vec<_>>();
        ranked.sort_by(|left, right| {
            right
                .1
                .total_cmp(&left.1)
                .then_with(|| left.0.entry.id.cmp(&right.0.entry.id))
        });
        ranked
    }

    /// `lab_resources`: what matches `query`, or with no query the size of
    /// the index by kind and category, so that an Agent can narrow it.
    pub(crate) fn search(&self, query: Option<&str>, kind: Option<&str>) -> Value {
        let Some(query) = query.filter(|query| !query.trim().is_empty()) else {
            let mut groups: BTreeMap<(String, String), usize> = BTreeMap::new();
            for Indexed { entry, .. } in &self.entries {
                if kind.is_none_or(|kind| entry.kind == kind) {
                    *groups
                        .entry((
                            entry.kind.clone(),
                            entry.category.clone().unwrap_or_else(|| "未分类".into()),
                        ))
                        .or_default() += 1;
                }
            }
            return json!({
                "total": groups.values().sum::<usize>(),
                "groups": groups
                    .into_iter()
                    .map(|((kind, category), count)| json!({"kind": kind, "category": category, "count": count}))
                    .collect::<Vec<_>>(),
                "next": "Pass a query describing what the task needs (subject, method, deliverable) to get matching entries.",
            });
        };
        let ranked = self.ranked(query, kind);
        json!({
            "matches": ranked.len(),
            "items": ranked
                .iter()
                .take(SEARCH_RESULTS)
                .map(|(indexed, _)| line(&indexed.entry))
                .collect::<Vec<_>>(),
            "next": if ranked.is_empty() {
                "Nothing matched. Try other words for the subject or method, or work without one."
            } else {
                "Load a skill's instructions with lab_skill; list an MCP server's tools with lab_mcp_tools."
            },
        })
    }

    /// Deterministic, conservative automatic candidate selection. Scores all
    /// eligible entries, then retains only those with task-specific evidence;
    /// context allowance determines which complete Skill bodies are injected.
    pub(crate) fn automatic(&self, brief: &str, kind: Option<&str>) -> Vec<(&LibraryEntry, f64)> {
        let ranked = self.ranked(brief, kind);
        let prompt_lang = prompt_language(brief);
        let mut selected: Vec<(&LibraryEntry, f64)> = Vec::new();
        let mut methods = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let mut method_groups: BTreeMap<(String, String), usize> = BTreeMap::new();
        for (indexed, score) in ranked {
            let metadata = &indexed.entry.metadata;
            if !metadata.automatic
                || metadata
                    .exclusions
                    .iter()
                    .any(|value| phrase_matches(brief, value))
            {
                continue;
            }
            let title = indexed.title.union(&indexed.hints).cloned().collect();
            let evidence = pieces(brief, &title, &indexed.description);
            let triggered = metadata
                .triggers
                .iter()
                .any(|value| phrase_matches(brief, value));
            if !triggered && (!metadata.triggers.is_empty() || !evidence.suggests()) {
                continue;
            }
            // Shared topic words do not make methods interchangeable: a
            // literature-search MCP and a review Skill can both be needed.
            // Remove duplicate IDs, identical methods from one source, and
            // overlapping automatic candidates within the same `method_group`.
            let method = (
                indexed.entry.kind.to_lowercase(),
                indexed.entry.source.to_lowercase(),
                indexed.entry.name.trim().to_lowercase(),
                indexed.entry.description.trim().to_lowercase(),
            );
            if !ids.insert(indexed.entry.id.as_str()) || !methods.insert(method) {
                continue;
            }
            if let Some(group) = metadata
                .method_group
                .as_deref()
                .map(str::trim)
                .filter(|group| !group.is_empty())
            {
                let key = (indexed.entry.kind.to_lowercase(), group.to_lowercase());
                if let Some(&existing_index) = method_groups.get(&key) {
                    let (existing_entry, existing_score) = selected[existing_index];
                    let candidate_lang = language_priority(&indexed.entry, prompt_lang);
                    let existing_lang = language_priority(existing_entry, prompt_lang);
                    let better = candidate_lang > existing_lang
                        || (candidate_lang == existing_lang
                            && score.total_cmp(&existing_score).is_gt());
                    if better {
                        selected[existing_index] = (&indexed.entry, score);
                    }
                    continue;
                }
                method_groups.insert(key, selected.len());
            }
            selected.push((&indexed.entry, score));
        }
        let mut complete = Vec::new();
        let mut included = BTreeSet::new();
        for (entry, score) in selected {
            self.with_dependencies(entry, score, &mut included, &mut complete);
        }
        complete
    }

    fn with_dependencies<'a>(
        &'a self,
        entry: &'a LibraryEntry,
        score: f64,
        included: &mut BTreeSet<String>,
        output: &mut Vec<(&'a LibraryEntry, f64)>,
    ) {
        if !included.insert(entry.id.clone()) {
            return;
        }
        for id in &entry.metadata.dependencies {
            if let Some(dependency) = self.entry(id) {
                self.with_dependencies(dependency, score, included, output);
            }
        }
        output.push((entry, score));
    }

    /// Compatibility view for the resource-library UI. Automatic Run routing
    /// uses `automatic` and records each candidate's disposition separately.
    pub(crate) fn suggest(&self, brief: &str) -> Vec<&LibraryEntry> {
        self.automatic(brief, None)
            .into_iter()
            .filter(|(entry, _)| entry.metadata.automatic)
            .take(SUGGESTIONS)
            .map(|(entry, _)| entry)
            .collect()
    }

    pub(crate) fn entry(&self, id: &str) -> Option<&LibraryEntry> {
        self.entries
            .iter()
            .map(|indexed| &indexed.entry)
            .find(|entry| entry.id == id)
    }
}

/// Decode a dispatch's resource policy before the Run payload is populated
/// with its frozen, selected IDs. Old non-empty `resources` remain exact
/// manual choices; old omitted/empty values now use automatic selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DispatchResourceSelection {
    Automatic,
    Manual(Vec<String>),
    None,
}

/// Optional overrides shared by HTTP dispatch and native coordinator tools.
/// Empty values serialize exactly as the pre-override request did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchResources {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_selection: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resource_reasons: BTreeMap<String, String>,
}

impl DispatchResources {
    pub fn validate(&self) -> Result<(), E> {
        dispatch_resource_selection(&json!(self)).map(|_| ())
    }

    pub(crate) fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub(crate) fn apply(&self, payload: &mut Value) -> Result<(), E> {
        self.validate()?;
        let values = serde_json::to_value(self).map_err(|_| E::InvalidInput)?;
        payload
            .as_object_mut()
            .ok_or(E::CorruptStore)?
            .extend(values.as_object().ok_or(E::InvalidInput)?.clone());
        Ok(())
    }
}

pub(crate) fn dispatch_resource_reasons(
    payload: &Value,
    selection: &DispatchResourceSelection,
) -> Result<BTreeMap<String, String>, E> {
    let reasons: BTreeMap<String, String> = match payload.get("resource_reasons") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(value) => serde_json::from_value(value.clone()).map_err(|_| E::InvalidInput)?,
    };
    for (id, reason) in &reasons {
        if !matches!(selection, DispatchResourceSelection::Manual(ids) if ids.contains(id))
            || reason.trim().is_empty()
            || reason.len() > MAX_RESOURCE_REASON_BYTES
            || reason.chars().any(char::is_control)
        {
            return Err(E::InvalidInput);
        }
    }
    Ok(reasons)
}

pub(crate) fn dispatch_resource_selection(payload: &Value) -> Result<DispatchResourceSelection, E> {
    let resources = match payload.get("resources") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => {
            serde_json::from_value::<Vec<String>>(value.clone()).map_err(|_| E::InvalidInput)?
        }
    };
    if resources.len() > MAX_DISPATCH_RESOURCE_IDS {
        return Err(E::InvalidInput);
    }
    let mut unique = BTreeSet::new();
    if resources.iter().any(|id| {
        id.trim().is_empty()
            || id.len() > 96
            || id.chars().any(char::is_control)
            || !unique.insert(id)
    }) {
        return Err(E::InvalidInput);
    }
    let policy = match payload.get("resource_selection") {
        None | Some(Value::Null) => None,
        Some(Value::String(mode)) => Some(mode.as_str()),
        Some(_) => return Err(E::InvalidInput),
    };
    let selection = match policy {
        // Frozen automatic IDs live only in the separately persisted routing
        // snapshot, never in the dispatch's explicit `resources` field.
        Some("automatic") if resources.is_empty() => Ok(DispatchResourceSelection::Automatic),
        Some("automatic") => Err(E::InvalidInput),
        Some("manual") => Ok(DispatchResourceSelection::Manual(resources)),
        Some("none") if resources.is_empty() => Ok(DispatchResourceSelection::None),
        Some("none") => Err(E::InvalidInput),
        Some(_) => Err(E::InvalidInput),
        None if resources.is_empty() => Ok(DispatchResourceSelection::Automatic),
        None => Ok(DispatchResourceSelection::Manual(resources)),
    }?;
    dispatch_resource_reasons(payload, &selection)?;
    Ok(selection)
}

/// What `lab_resources` answers for `query` over `entries`. The page that
/// manages the library shows the user exactly what an Agent would get.
pub fn search_library(
    entries: Vec<LibraryEntry>,
    query: Option<&str>,
    kind: Option<&str>,
) -> Value {
    Router::new(entries).search(query, kind)
}

/// What Lab suggests on its own for a task described by `brief`.
pub fn suggest_library(entries: Vec<LibraryEntry>, brief: &str) -> Vec<LibraryEntry> {
    Router::new(entries)
        .suggest(brief)
        .into_iter()
        .cloned()
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoutedResource {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub reason: String,
    pub status: String,
    pub detail: Option<String>,
    /// Compatible with this executor's delivery paths, not a delivery receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_feasible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_demand_available: Option<bool>,
    /// SHA-256 of the complete core SKILL.md UTF-8 bytes, without Lab headers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_bytes: Option<u64>,
}

/// Target adapter's per-launch Lab tool channels. Actual launch projection and
/// resource invocation are observed separately after dispatch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResourceExecutorCapabilities {
    #[serde(default)]
    pub lab_mcp: bool,
    #[serde(default)]
    pub lab_skill: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResourceRoutingRecord {
    pub task_id: String,
    pub run_id: String,
    pub instance_id: String,
    pub mode: String,
    pub revision: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_capabilities: Option<ResourceExecutorCapabilities>,
    pub resources: Vec<RoutedResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SkillInjection {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub reason: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResourceRoutingSnapshot {
    pub record: ResourceRoutingRecord,
    pub injections: Vec<SkillInjection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_estimate: Option<ResourceInputEstimate>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub requested_reasons: BTreeMap<String, String>,
}

/// Local preparation facts, kept with the snapshot rather than claiming a
/// native input-token measurement in the user-facing delivery receipt.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ResourceInputEstimate {
    known_input_tokens: u64,
    window_tokens: Option<u64>,
    used_tokens: Option<u64>,
    material_list: String,
    note: String,
}

impl ProjectController {
    pub(crate) fn router(&self) -> Result<Router, E> {
        self.factory.library_checked().map(Router::new)
    }

    fn refuse_manual_mcp(&mut self, instance_id: &str, mcp_ids: &[&str]) -> Result<(), E> {
        if mcp_ids.is_empty() {
            return Ok(());
        }
        self.last_tool_error_detail = Some(format!(
            "执行器 {instance_id} 没有 Lab MCP 调用通道，无法提供手选资源：{}。请选择具备 Lab 工具桥的执行器，或移除这些 MCP 后重新派发。",
            mcp_ids.join("、")
        ));
        Err(E::ResourceBridgeUnavailable)
    }

    /// Check before continuation can withdraw an unstarted Run, or before a
    /// new-task rule exception is proposed. Full routing stays at its existing
    /// freeze point, including catalog/model/body reads and Run identity.
    pub(crate) fn check_manual_resource_bridge(
        &mut self,
        instance_id: &str,
        selection: &DispatchResourceSelection,
    ) -> Result<(), E> {
        let DispatchResourceSelection::Manual(ids) = selection else {
            return Ok(());
        };
        if ids.is_empty() {
            return Ok(());
        }
        let state = self.state()?;
        let instance = state.instances.get(instance_id).ok_or(E::NotFound)?;
        if self.factory.can_coordinate(instance) {
            return Ok(());
        }
        let router = self.router()?;
        let entries = ids
            .iter()
            .map(|id| router.entry(id).ok_or(E::NotFound))
            .collect::<Result<Vec<_>, _>>()?;
        let mcp_ids = entries
            .iter()
            .filter(|entry| entry.kind == "mcp")
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>();
        self.refuse_manual_mcp(instance_id, &mcp_ids)
    }

    /// `lab_resources`.
    pub(crate) fn resources_tool(&self, args: Value) -> Result<Value, E> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Search {
            #[serde(default)]
            query: Option<String>,
            #[serde(default)]
            kind: Option<String>,
        }
        let search: Search = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
        if search
            .kind
            .as_deref()
            .is_some_and(|kind| !matches!(kind, "skill" | "mcp"))
            || search
                .query
                .as_ref()
                .is_some_and(|query| query.len() > 2048)
        {
            return Err(E::InvalidInput);
        }
        Ok(self
            .router()?
            .search(search.query.as_deref(), search.kind.as_deref()))
    }

    /// `lab_skill`: the instructions of one Skill, or another of its files.
    /// The result is the text itself, with one header line naming what it is.
    pub(crate) fn skill_tool(
        &self,
        args: Value,
        worker: Option<&WorkerAssignment>,
    ) -> Result<Value, E> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Load {
            id: String,
            #[serde(default)]
            file: Option<String>,
            #[serde(default)]
            offset: Option<usize>,
        }
        let load: Load = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
        if load.id.len() > 96 || load.file.as_ref().is_some_and(|file| file.len() > 512) {
            return Err(E::InvalidInput);
        }
        let frozen = worker
            .map(|worker| self.frozen_resource_routing(&worker.task_id, &worker.run_id))
            .transpose()?
            .flatten();
        let selected = frozen.as_ref().and_then(|snapshot| {
            snapshot
                .record
                .resources
                .iter()
                .find(|resource| resource.kind == "skill" && resource.id == load.id)
        });
        if selected.is_some()
            && !self
                .factory
                .library_checked()?
                .iter()
                .any(|entry| entry.kind == "skill" && entry.id == load.id)
        {
            return Ok(
                json!({"error":"selected_skill_unavailable","resource_id":load.id,
                "version":selected.and_then(|resource| resource.version.as_deref()),
                "message":"本 Run 选定的 Skill 当前已移除或停用；本次未读取正文。"}),
            );
        }
        let requested_file = load
            .file
            .as_deref()
            .unwrap_or("SKILL.md")
            .replace('\\', "/");
        let requested_file = requested_file.trim_start_matches("./");
        if requested_file == "SKILL.md"
            && let Some(injection) = frozen.as_ref().and_then(|snapshot| {
                snapshot
                    .injections
                    .iter()
                    .find(|injection| injection.id == load.id)
            })
        {
            let version = injection.version.as_deref().unwrap_or("未提供");
            let body = format!(
                "[本 Run 已冻结技能 {} · 版本 {version}]\n{}",
                injection.name, injection.body
            );
            return Ok(Value::String(skill_page(
                &body,
                load.offset.unwrap_or(0),
                version,
            )));
        }
        let skill = match self.factory.skill_text(&load.id, load.file.as_deref()) {
            Ok(skill) => skill,
            Err(error) if selected.is_some() => {
                return Ok(json!({
                    "error":"selected_skill_unavailable",
                    "message":"本 Run 选定的 Skill 文件当前不可读取；可能已停用、删除或文件缺失。未读取其他版本。",
                    "resource_id":load.id,"version":selected.and_then(|resource| resource.version.as_deref()),
                    "cause":error.code()
                }));
            }
            Err(error) => return Err(error),
        };
        if let Some(selected) = selected
            && selected.version != skill.version
        {
            return Ok(
                json!({"error":"selected_skill_version_changed","resource_id":load.id,
                "expected_version":selected.version,"current_version":skill.version,
                "message":"Skill 已在派发后更新，本 Run 选定版本的文件当前不可用；未返回新版正文。请沿原任务核对后再创建新 Run。"}),
            );
        }
        // One page per call, cut between characters.
        let boundary = |mut at: usize| {
            at = at.min(skill.text.len());
            while !skill.text.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        let start = boundary(load.offset.unwrap_or(0));
        let end = boundary(start + SKILL_PAGE);
        let mut header = format!(
            "[技能 {} · 版本 {} · 文件 {}]",
            skill.name,
            skill.version.as_deref().unwrap_or("未提供"),
            skill.file
        );
        if load.file.is_none() && start == 0 {
            let others = skill
                .files
                .iter()
                .filter(|file| **file != skill.file)
                .cloned()
                .collect::<Vec<_>>();
            if !others.is_empty() {
                header.push_str(&format!(
                    "\n[本技能的其他文件，正文提到时用 lab_skill 的 file 参数读取：{}]",
                    others.join("、")
                ));
            }
            if let Some(directory) = &skill.directory {
                header.push_str(&format!(
                    "\n[技能目录（可用原生工具读取或运行其中的脚本）：{directory}]"
                ));
            }
            if let Some(attribution) = &skill.attribution {
                header.push_str(&format!("\n[{attribution}]"));
            }
        }
        let mut body = format!("{header}\n\n{}", &skill.text[start..end]);
        if end < skill.text.len() {
            body.push_str(&format!(
                "\n\n[未完：本文件共 {} 字节，已返回到第 {end} 字节。继续读取时传 offset={end}。]",
                skill.text.len()
            ));
        }
        Ok(Value::String(body))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_resource_routing(
        &mut self,
        task_id: &str,
        run_id: &str,
        revision: u32,
        instance_id: &str,
        brief: &str,
        selection: &DispatchResourceSelection,
        reasons: &BTreeMap<String, String>,
        requested_model: Option<&str>,
        requirements: &Requirements,
        capabilities: ResourceExecutorCapabilities,
    ) -> Result<ResourceRoutingSnapshot, E> {
        let (router, notice) = if matches!(selection, DispatchResourceSelection::None) {
            (Router::new(Vec::new()), None)
        } else {
            match self.router() {
                Ok(router) => (router, None),
                Err(_) if matches!(selection, DispatchResourceSelection::Automatic) => (
                    Router::new(Vec::new()),
                    Some("资源目录暂时无法读取，未能完成本次自动选择；本次不附加按需资源。".into()),
                ),
                Err(error) => return Err(error),
            }
        };
        let chosen: Vec<(&LibraryEntry, f64)> =
            if let DispatchResourceSelection::Manual(ids) = selection {
                let mut exact = Vec::with_capacity(ids.len());
                for id in ids {
                    exact.push((router.entry(id).ok_or(E::NotFound)?, 1.0));
                }
                exact
            } else if matches!(selection, DispatchResourceSelection::Automatic) {
                router.automatic(brief, None)
            } else {
                Vec::new()
            };
        if !capabilities.lab_mcp && matches!(selection, DispatchResourceSelection::Manual(_)) {
            let mcp_ids = chosen
                .iter()
                .filter(|(entry, _)| entry.kind == "mcp")
                .map(|(entry, _)| entry.id.as_str())
                .collect::<Vec<_>>();
            self.refuse_manual_mcp(instance_id, &mcp_ids)?;
        }
        let mut required_by: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (entry, _) in &chosen {
            for dependency in &entry.metadata.dependencies {
                required_by
                    .entry(dependency.clone())
                    .or_default()
                    .push(entry.name.clone());
            }
        }

        let (mut remaining, input_estimate) = self.resource_context_budget(
            task_id,
            run_id,
            revision,
            instance_id,
            requested_model,
            requirements,
        )?;
        let estimated_budget = remaining.is_none();
        if estimated_budget {
            remaining = Some(UNKNOWN_CONTEXT_STARTER_TOKENS);
        }
        let mode = match selection {
            DispatchResourceSelection::Automatic => "automatic",
            DispatchResourceSelection::Manual(_) => "manual",
            DispatchResourceSelection::None => "none",
        };
        let mut resources = Vec::with_capacity(chosen.len());
        let mut injections = Vec::new();
        for (entry, _score) in chosen {
            let title = terms(&entry.name)
                .union(&metadata_terms(&entry.metadata))
                .cloned()
                .collect();
            let evidence = pieces(brief, &title, &terms(&entry.description));
            let reason = if matches!(selection, DispatchResourceSelection::Manual(_)) {
                reasons
                    .get(&entry.id)
                    .cloned()
                    .unwrap_or_else(|| "按本次派工明确指定的资源清单选择。".into())
            } else if let Some(dependents) = required_by.get(entry.id.as_str()) {
                format!(
                    "作为「{}」声明的前置 Skill 一并选择。",
                    dependents
                        .iter()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("、")
                )
            } else {
                let triggered = entry
                    .metadata
                    .triggers
                    .iter()
                    .filter(|value| phrase_matches(brief, value))
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>();
                let matches = if triggered.is_empty() {
                    evidence.matched.iter().take(6).cloned().collect::<Vec<_>>()
                } else {
                    triggered
                };
                format!(
                    "任务中的「{}」与该资源用途及触发条件匹配。",
                    matches.join("、")
                )
            };
            let mut resource = RoutedResource {
                id: entry.id.clone(),
                kind: entry.kind.clone(),
                name: entry.name.clone(),
                version: entry.version.clone(),
                source: Some(entry.source.clone()),
                reason,
                status: "selected".into(),
                detail: None,
                selection_feasible: Some(true),
                on_demand_available: Some(if entry.kind == "mcp" {
                    capabilities.lab_mcp
                } else {
                    capabilities.lab_skill
                }),
                content_digest: None,
                content_bytes: None,
            };
            if entry.kind == "mcp" {
                if !capabilities.lab_mcp {
                    resource.status = "skipped".into();
                    resource.selection_feasible = Some(false);
                    resource.detail = Some(
                        "当前执行器未提供 Lab 工具桥，无法使用 lab_mcp_tools / lab_mcp_call；自动选择已跳过此 MCP。".into(),
                    );
                }
                resources.push(resource);
                continue;
            }
            let missing_dependencies = entry
                .metadata
                .dependencies
                .iter()
                .filter(|id| router.entry(id).is_none())
                .cloned()
                .collect::<Vec<_>>();
            if !missing_dependencies.is_empty() {
                resource.status = "deferred".into();
                resource.detail = Some(format!(
                    "所需 Skill 当前未提供或已停用：{}；未注入依赖不完整的方法。",
                    missing_dependencies.join("、"),
                ));
                resources.push(resource);
                continue;
            }
            let allowance = remaining.unwrap_or(0);
            let skill = match self.factory.skill_text(&entry.id, None) {
                Ok(skill)
                    if skill.file == "SKILL.md"
                        && !skill.text.is_empty()
                        && entry.version.as_deref() == skill.version.as_deref() =>
                {
                    skill
                }
                Ok(_) => {
                    resource.status = "failed".into();
                    resource.detail =
                        Some("核心 SKILL.md 为空或读取版本与目录不一致，未注入。".into());
                    resources.push(resource);
                    continue;
                }
                Err(_) => {
                    resource.status = "failed".into();
                    resource.detail = Some("完整读取核心 SKILL.md 失败。".into());
                    resources.push(resource);
                    continue;
                }
            };
            let mut body = format!("[技能 {} · 文件 {}]", skill.name, skill.file);
            let others = skill
                .files
                .iter()
                .filter(|file| **file != skill.file)
                .cloned()
                .collect::<Vec<_>>();
            if !others.is_empty() {
                if capabilities.lab_skill {
                    body.push_str(&format!(
                        "\n[相关文件需要时用 lab_skill 的 file 参数读取：{}]",
                        others.join("、")
                    ));
                } else {
                    body.push_str(&format!(
                        "\n[相关文件：{}；当前执行器无 lab_skill 按需读取通道，相关文件未随本次正文交付。]",
                        others.join("、")
                    ));
                }
            }
            if let Some(directory) = &skill.directory {
                body.push_str(&format!("\n[技能目录：{directory}]"));
            }
            if let Some(attribution) = &skill.attribution {
                body.push_str(&format!("\n[{attribution}]"));
            }
            body.push_str(&format!("\n\n{}", skill.text));
            let estimated_tokens = estimate_tokens(&body);
            if estimated_budget && estimated_tokens > UNKNOWN_CONTEXT_CORE_TOKENS {
                resource.status = "deferred".into();
                resource.detail = Some("上下文窗口未知，本次只完整注入短篇核心方法。".into());
                resources.push(resource);
                continue;
            }
            if estimated_tokens > allowance {
                resource.status = "deferred".into();
                resource.detail = Some(if estimated_budget {
                    "上下文窗口未知，本次保守估计的注入空间已用完。".into()
                } else {
                    format!(
                        "核心文件估算约 {estimated_tokens} tokens，超过剩余注入预算 {allowance} tokens；正文未截断。"
                    )
                });
                resources.push(resource);
                continue;
            }
            remaining = Some(allowance.saturating_sub(estimated_tokens));
            let content_digest = digest(&SHA256, skill.text.as_bytes())
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            resource.content_digest = Some(content_digest.clone());
            resource.content_bytes = Some(skill.text.len() as u64);
            injections.push(SkillInjection {
                id: entry.id.clone(),
                name: entry.name.clone(),
                version: entry.version.clone(),
                reason: resource.reason.clone(),
                body,
                content_digest: Some(content_digest),
                content_bytes: resource.content_bytes,
            });
            resource.status = "injected".into();
            resource.detail =
                estimated_budget.then(|| "上下文窗口未知，按保守估计完整注入短篇核心方法。".into());
            resources.push(resource);
        }
        for resource in &mut resources {
            if resource.kind == "skill" && resource.status != "injected" {
                resource.selection_feasible = Some(capabilities.lab_skill);
                resource.detail = Some(skill_deferral_detail(
                    resource.detail.as_deref().unwrap_or("完整核心正文未内联。"),
                    resource.on_demand_available,
                ));
            }
        }
        Ok(ResourceRoutingSnapshot {
            record: ResourceRoutingRecord {
                task_id: task_id.into(),
                run_id: run_id.into(),
                instance_id: instance_id.into(),
                mode: mode.into(),
                revision,
                selected_at_ms: crate::activity_store::now_ms(),
                selection_method: Some(
                    match selection {
                        DispatchResourceSelection::Automatic => "local_match",
                        DispatchResourceSelection::Manual(_) => "explicit",
                        DispatchResourceSelection::None => "none",
                    }
                    .into(),
                ),
                executor_capabilities: Some(capabilities),
                resources,
                notice,
            },
            injections,
            input_estimate: Some(input_estimate),
            requested_reasons: reasons.clone(),
        })
    }

    fn resource_context_budget(
        &self,
        task_id: &str,
        run_id: &str,
        revision: u32,
        instance_id: &str,
        requested_model: Option<&str>,
        requirements: &Requirements,
    ) -> Result<(Option<u64>, ResourceInputEstimate), E> {
        let state = self.state()?;
        let instance = state.instances.get(instance_id).ok_or(E::NotFound)?;
        let model = requested_model.or(instance.model.as_deref());
        // Only use readings belonging to this exact Task/Run. The instance's
        // other sessions are independent contexts and never lend their count.
        let run_reading = self
            .conversation
            .latest_run_turn(task_id, run_id)?
            .and_then(|turn| turn.context);
        let model_window = self.context_window_tokens(instance_id, model);
        let window = match run_reading
            .and_then(|reading| reading.window_tokens)
            .or(model_window)
        {
            Some(window) => Some(window),
            None => self.observed_instance_context_window(&state, instance, requested_model)?,
        };
        let (known_input_tokens, material_list) =
            self.resource_static_input_cost(task_id, run_id, revision, instance_id, requirements)?;
        let estimate = ResourceInputEstimate {
            known_input_tokens,
            window_tokens: window,
            used_tokens: run_reading.and_then(|reading| reading.used_tokens),
            material_list,
            note: "估算已含执行者协作提示、任务要求、实例常驻说明、任务角色、Fine 规则、已采用项目约定及可取得的资料清单；原生隐藏提示和未来工具结果由余量承载，未当作实际 token 用量。".into(),
        };
        let Some(window) = window else {
            return Ok((None, estimate));
        };
        let available = match run_reading {
            Some(reading) => {
                let Some(used) = reading.used_tokens else {
                    // A same-Run reading that omits usage is explicitly
                    // unknown; do not replace it with a fresh empty window.
                    return Ok((None, estimate));
                };
                window.saturating_sub(used)
            }
            None => window,
        };
        // Leave most of the remaining window for the task, its working turns,
        // and materials. Charge the assignment itself before considering any
        // Skill body; this is a selection budget, not a Run-wide cap.
        let remaining = available.saturating_sub(known_input_tokens);
        let allowance = remaining / 5;
        Ok((Some(allowance), estimate))
    }

    /// Fallback for runtimes whose local catalog omits `context_tokens` (e.g.
    /// Claude Code): borrow ONLY `window_tokens` (never `used_tokens`) from
    /// the latest persisted turn of the exact same `instance_id` whose
    /// `observed_model` matches the effective model (or matches the same
    /// `instance_version` when native-default / alias with consistent
    /// `observed_model`). Returns `None` when no real report exists.
    fn observed_instance_context_window(
        &self,
        state: &crate::LabState,
        instance: &crate::AgentInstance,
        requested_model: Option<&str>,
    ) -> Result<Option<u64>, E> {
        let offer = self.model_offer_for(instance);
        let explicit_model = requested_model.or(instance.model.as_deref());
        let effective_model = explicit_model.or(offer.default_model.as_deref());
        let latest_observed = self
            .conversation
            .latest_instance_observed_model(&instance.instance_id, explicit_model)?;
        let single_instance_version = state
            .instance_versions
            .get(&instance.instance_id)
            .is_none_or(|versions| versions.keys().all(|version| *version == instance.version));
        for turn in self
            .conversation
            .recent_instance_window_turns(&instance.instance_id, 64)?
        {
            if turn.instance_id != instance.instance_id {
                continue;
            }
            let Some(window) = turn
                .context
                .and_then(|reading| reading.window_tokens)
                .filter(|window| *window > 0)
            else {
                continue;
            };
            let Some(obs) = self.conversation.attempt_observation(&turn.attempt_id)? else {
                continue;
            };
            if obs.instance_id != instance.instance_id || obs.runtime != instance.runtime {
                continue;
            }
            if let (Some(observed), Some(target)) = (obs.observed_model.as_deref(), effective_model)
                && crate::model_choice::model_matches_offer(observed, target, &offer)
            {
                return Ok(Some(window));
            }
            let same_version = single_instance_version
                || self.channels.values().any(|channel| {
                    channel.context.attempt_id == turn.attempt_id
                        && channel.context.instance.instance_id == instance.instance_id
                        && channel.context.instance.version == instance.version
                })
                || state
                    .native_model_menus
                    .get(&instance.instance_id)
                    .is_some_and(|saved| {
                        saved.attempt_id == turn.attempt_id
                            && saved.instance_version == instance.version
                    });
            if !same_version || obs.launch.requested_model.as_deref() != explicit_model {
                continue;
            }
            let consistent_with_latest =
                match (obs.observed_model.as_deref(), latest_observed.as_deref()) {
                    (Some(observed), Some(latest)) => observed == latest,
                    (None, None) => explicit_model.is_none(),
                    _ => false,
                };
            if !consistent_with_latest {
                continue;
            }
            if explicit_model.is_none() {
                let consistent_with_default = match (
                    offer.default_model.as_deref(),
                    obs.observed_model.as_deref(),
                ) {
                    (None, _) => true,
                    (Some(default), Some(observed)) => {
                        crate::model_choice::model_matches_offer(observed, default, &offer)
                            || obs.launch.channel_model.as_deref() == Some(default)
                    }
                    (Some(default), None) => obs.launch.channel_model.as_deref() == Some(default),
                };
                if !consistent_with_default {
                    continue;
                }
            }
            return Ok(Some(window));
        }
        Ok(None)
    }

    fn resource_static_input_cost(
        &self,
        task_id: &str,
        run_id: &str,
        revision: u32,
        instance_id: &str,
        requirements: &Requirements,
    ) -> Result<(u64, String), E> {
        let state = self.state()?;
        let task = prismlab_domain::TaskId::new(task_id).map_err(|_| E::InvalidInput)?;
        let mut context = crate::prompts::executor_instructions().to_owned();
        context.push_str(
            &json!({"task":task_id,"run":run_id,"revision":revision,
            "instance":instance_id,"project":state.project_id,"requirements":requirements})
            .to_string(),
        );
        if let Some(instructions) = state.instance_instructions.get(instance_id) {
            context.push_str(instructions);
        }
        if let Some(config) = self
            .application
            .task_customization(&task)
            .map_err(crate::app_error)?
        {
            context.push_str(&config.role.label);
            context.push_str(&config.role.instructions);
        }
        context.push_str(&self.adopted_convention_context()?);
        if state.mode == crate::ControlMode::Fine {
            let rules = requirements.fine_rules.clone().unwrap_or_default();
            context.push_str(&json!(rules).to_string());
            if let prismlab_application::FineToolRules::TaskApproved { test_commands, .. } = &rules
            {
                for command in test_commands {
                    if let Some(command) =
                        prismlab_host::approved_test_command(&self.registration.workspace, command)
                    {
                        context.push_str(&json!({"command":command}).to_string());
                    }
                }
            }
        }
        let frozen_materials = match self
            .application
            .material_input_group(&task, run_id, revision)
        {
            Ok(group) => group,
            Err(prismlab_application::ApplicationError::NotFound) => None,
            Err(error) => return Err(crate::app_error(error)),
        };
        let material_list = if let Some(group) = frozen_materials {
            for item in group.inputs {
                context.push_str(
                    &json!({"material_id":item.material_id,"version":item.version,
                    "title":item.title,"kind":item.kind,"adopted":item.adopted_turn_id.is_some()})
                    .to_string(),
                );
            }
            "run_frozen"
        } else {
            match self.application.material_input_selection(&task, revision) {
                Ok(selection) => {
                    for input in selection.inputs {
                        let item = self
                            .application
                            .material(&input.material_id, Some(&input.version))
                            .map_err(crate::app_error)?;
                        context.push_str(
                            &json!({"material_id":item.material_id,"version":item.version,
                            "title":item.title,"kind":item.kind,"adopted":false})
                            .to_string(),
                        );
                    }
                    "task_saved"
                }
                Err(prismlab_application::ApplicationError::NotFound) => "not_saved_yet",
                Err(error) => return Err(crate::app_error(error)),
            }
        };
        // Covers labels, context envelopes, ordinary material-list headings and
        // a not-yet-saved selection. Full material content is read later by tools.
        Ok((
            estimate_tokens(&context).saturating_add(1_024),
            material_list.into(),
        ))
    }

    pub(crate) fn frozen_resource_routing(
        &self,
        task_id: &str,
        run_id: &str,
    ) -> Result<Option<ResourceRoutingSnapshot>, E> {
        let id = resource_routing_snapshot_id(run_id);
        match self
            .conversation
            .tool_result(&id, &json!({"task_id":task_id,"run_id":run_id}))?
        {
            Some(value) => serde_json::from_value(value)
                .map(Some)
                .map_err(|_| E::CorruptStore),
            None => Ok(None),
        }
    }

    pub(crate) fn freeze_resource_routing(
        &mut self,
        snapshot: &ResourceRoutingSnapshot,
    ) -> Result<(), E> {
        let id = resource_routing_snapshot_id(&snapshot.record.run_id);
        let request = json!({"task_id":snapshot.record.task_id,"run_id":snapshot.record.run_id});
        if let Some(saved) = self.conversation.begin_tool(&id, &request)? {
            let saved: ResourceRoutingSnapshot =
                serde_json::from_value(saved).map_err(|_| E::CorruptStore)?;
            if saved != *snapshot {
                return Err(E::IdempotencyConflict);
            }
        } else {
            self.conversation.finish_tool(
                &id,
                &serde_json::to_value(snapshot).map_err(|_| E::InvalidInput)?,
            )?;
        }
        Ok(())
    }

    /// Freeze or reload the resource decision for exactly one Task revision
    /// and Run. A retry/replay never consults today's library again.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resource_routing_for_run(
        &mut self,
        task_id: &str,
        run_id: &str,
        revision: u32,
        instance_id: &str,
        requirements: &Requirements,
        selection: &DispatchResourceSelection,
        reasons: &BTreeMap<String, String>,
        model: Option<&str>,
    ) -> Result<ResourceRoutingSnapshot, E> {
        if let Some(snapshot) = self.frozen_resource_routing(task_id, run_id)? {
            if snapshot.record.task_id != task_id
                || snapshot.record.run_id != run_id
                || snapshot.record.revision != revision
                || snapshot.record.instance_id != instance_id
                || snapshot.requested_reasons != *reasons
                || snapshot.record.mode
                    != match selection {
                        DispatchResourceSelection::Automatic => "automatic",
                        DispatchResourceSelection::Manual(_) => "manual",
                        DispatchResourceSelection::None => "none",
                    }
            {
                return Err(E::IdempotencyConflict);
            }
            if let DispatchResourceSelection::Manual(ids) = selection
                && {
                    snapshot.record.mode != "manual"
                        || snapshot
                            .record
                            .resources
                            .iter()
                            .map(|item| item.id.as_str())
                            .collect::<Vec<_>>()
                            != ids.iter().map(String::as_str).collect::<Vec<_>>()
                }
            {
                return Err(E::IdempotencyConflict);
            }
            if matches!(selection, DispatchResourceSelection::None)
                && !snapshot.record.resources.is_empty()
            {
                return Err(E::IdempotencyConflict);
            }
            Self::resource_routing_input(&snapshot)?;
            return Ok(snapshot);
        }

        let brief = format!(
            "{}\n工作范围：{}\n交付物：{}\n完成标准：{}",
            requirements.goal,
            requirements.work_scope,
            requirements.deliverables.join("\n"),
            requirements.acceptance_criteria.join("\n"),
        );
        let state = self.state()?;
        let instance = state.instances.get(instance_id).ok_or(E::NotFound)?;
        // can_coordinate's factory contract is per-launch Lab tool injection,
        // independent of the role assigned to this particular instance.
        let lab_tools = self.factory.can_coordinate(instance);
        let capabilities = ResourceExecutorCapabilities {
            lab_mcp: lab_tools,
            lab_skill: lab_tools,
        };
        let snapshot = self.prepare_resource_routing(
            task_id,
            run_id,
            revision,
            instance_id,
            &brief,
            selection,
            reasons,
            model,
            requirements,
            capabilities,
        )?;
        let mut snapshot = snapshot;
        fit_routing_message(&mut snapshot)?;
        self.freeze_resource_routing(&snapshot)?;
        Ok(snapshot)
    }

    pub(crate) fn freeze_dispatch_resources(
        &mut self,
        payload: &mut Value,
    ) -> Result<ResourceRoutingSnapshot, E> {
        let selection = dispatch_resource_selection(payload)?;
        let reasons = dispatch_resource_reasons(payload, &selection)?;
        let task_id = payload["task"].as_str().ok_or(E::CorruptStore)?;
        let run_id = payload["run"].as_str().ok_or(E::CorruptStore)?;
        let revision = match payload.get("revision") {
            None | Some(Value::Null) => 1,
            Some(value) => value
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0)
                .ok_or(E::CorruptStore)?,
        };
        let instance_id = payload["instance"].as_str().ok_or(E::CorruptStore)?;
        let requirements: Requirements =
            serde_json::from_value(payload["requirements"].clone()).map_err(|_| E::CorruptStore)?;
        let model = payload["model"]
            .as_str()
            .or_else(|| payload["model_choice"]["model"].as_str())
            .or_else(|| payload["governance"]["selection"]["model"]["id"].as_str())
            .or_else(|| payload["execution_snapshot"]["model"]["id"].as_str());
        let snapshot = self.resource_routing_for_run(
            task_id,
            run_id,
            revision,
            instance_id,
            &requirements,
            &selection,
            &reasons,
            model,
        )?;
        Self::resource_routing_input(&snapshot)?;
        if snapshot.record.mode == "manual" {
            payload["resources"] = json!(
                snapshot
                    .record
                    .resources
                    .iter()
                    .map(|item| item.id.clone())
                    .collect::<Vec<_>>()
            );
        } else if let Some(object) = payload.as_object_mut() {
            object.remove("resources");
        }
        payload["resource_selection"] = json!(snapshot.record.mode);
        Ok(snapshot)
    }

    pub(crate) fn resource_routing_input(snapshot: &ResourceRoutingSnapshot) -> Result<String, E> {
        let message = routing_message(snapshot)?;
        let text = serde_json::to_string(&message).map_err(|_| E::InvalidInput)?;
        if text.len() > MAX_ROUTING_INPUT_BYTES {
            return Err(E::InvalidInput);
        }
        Ok(text)
    }
}

/// A call to an MCP server of the on-demand index: checked under the owner
/// lock, carried out by the host without it, then answered through
/// `finish_mcp_tool`.
#[derive(Debug, Clone)]
pub struct McpToolPreparation {
    rpc_id: Value,
    session: String,
    turn: String,
    /// The server's identifier in the index.
    pub server: String,
    /// A resource selected for this Run must keep its frozen definition.
    /// None retains the ordinary on-demand behavior for other services.
    pub expected_version: Option<String>,
    /// The tool to call; `None` lists the server's tools.
    pub tool: Option<String>,
    /// The tool's arguments, or for a listing the one tool to describe.
    pub arguments: Value,
    /// The Project's workspace: the server's working directory.
    pub workspace: std::path::PathBuf,
    /// Bounded task-revision context used to route large server catalogs.
    pub task_query: String,
}

const MCP_TASK_QUERY_CHARS: usize = 2048;

fn mcp_task_query(
    task: Option<&prismlab_domain::Task>,
    revision: Option<u32>,
) -> Result<String, E> {
    let Some(task) = task else {
        return Ok(String::new());
    };
    let revision = revision.ok_or(E::CorruptStore)?;
    let requirements = &task
        .revisions()
        .iter()
        .find(|candidate| candidate.number.get() == revision)
        .ok_or(E::CorruptStore)?
        .requirements;
    Ok(format!(
        "Goal: {}\nWork scope: {}\nDeliverables: {}\nAcceptance criteria: {}",
        requirements.goal(),
        requirements.work_scope(),
        requirements.deliverables().join("; "),
        requirements.acceptance_criteria().join("; "),
    )
    .chars()
    .take(MCP_TASK_QUERY_CHARS)
    .collect())
}

/// The first bounded outcome is durable before its message is projected.
/// An external transport error does not prove the absence of side effects.
#[derive(Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct McpOutcome {
    unknown: bool,
    is_error: bool,
    text: String,
    truncated: bool,
}

impl McpOutcome {
    fn captured(outcome: Result<(String, bool), String>) -> Self {
        let (text, unknown, is_error, limit) = match outcome {
            Ok((text, is_error)) => (text, false, is_error, MCP_APPROVED_RESULT),
            Err(reason) => (reason, true, true, 2048),
        };
        let cut = crate::activity::boundary(&text, limit);
        Self {
            unknown,
            is_error,
            text: text[..cut].into(),
            truncated: cut < text.len(),
        }
    }

    fn message(&self, approval: &crate::Approval) -> String {
        let server = approval.payload["server"].as_str().unwrap_or_default();
        let what = match approval.payload["tool"].as_str() {
            Some(tool) => format!("{server} 的 {tool}"),
            None => match approval.payload["arguments"].as_str() {
                Some(selected) => format!("{server} 的 {selected} 输入 schema"),
                None => format!("{server} 的工具列表"),
            },
        };
        if self.unknown {
            format!(
                "用户批准的工具服务调用未取得确定结果：{what}。请核对原调用及副作用后再决定下一步；Lab 不重放这次调用。原因：{}{}",
                self.text,
                if self.truncated {
                    "（原因已截断）"
                } else {
                    ""
                },
            )
        } else {
            format!(
                "用户批准的工具服务调用已执行：{what}{}。结果{}：\n{}",
                if self.is_error {
                    "，工具报告了错误"
                } else {
                    ""
                },
                if self.truncated {
                    "（较长，只保留前一部分）"
                } else {
                    ""
                },
                self.text,
            )
        }
    }
}

pub(crate) fn mcp_call_uncertain(approval: &crate::Approval) -> bool {
    approval.kind == "mcp_call"
        && approval.payload["mcp_effects_checked"] != true
        && (matches!(
            approval.payload["mcp_state"].as_str(),
            Some("claimed" | "outcome_unknown")
        ) || approval.payload["mcp_state"] == "approved"
            && approval.payload["mcp_lifecycle"] != 1)
}

pub(crate) fn session_mcp_uncertain(state: &crate::LabState, session: &str) -> bool {
    state
        .approvals
        .values()
        .any(|approval| approval.payload["session"] == session && mcp_call_uncertain(approval))
}

pub(crate) fn mcp_call_unfinished(approval: &crate::Approval) -> bool {
    approval.kind == "mcp_call"
        && (approval.decision.is_none() && approval.payload["invalidated"] != true
            || matches!(
                approval.payload["mcp_state"].as_str(),
                Some("approved" | "claimed" | "result_saved")
            )
            || mcp_call_uncertain(approval))
}

pub(crate) fn mcp_in_scope(approval: &crate::Approval, scope: &crate::ControlScope) -> bool {
    approval.kind == "mcp_call"
        && match scope {
            crate::ControlScope::Project => true,
            crate::ControlScope::Coordinator => {
                approval.task_id.is_none() && approval.payload["run"].is_null()
            }
            crate::ControlScope::Run { task_id, run_id } => {
                approval.task_id.as_ref() == Some(task_id) && approval.payload["run"] == *run_id
            }
        }
}

/// Stops execution authorization, not an already observed external result.
/// A claimed call stays unknown until its result arrives or the user checks
/// its effects through the original session's recovery decision.
pub(crate) fn invalidate_mcp_approval(
    approval: &mut crate::Approval,
    reason: &str,
    effects_checked: bool,
) {
    if approval.kind != "mcp_call" {
        return;
    }
    if effects_checked && mcp_call_uncertain(approval) {
        approval.payload["mcp_effects_checked"] = json!(true);
    }
    if approval.payload["mcp_outcome"].is_object()
        || matches!(
            approval.payload["mcp_state"].as_str(),
            Some("denied" | "cancelled" | "returned" | "ran")
        )
    {
        return;
    }
    approval.payload["invalidated"] = json!(true);
    approval.payload["allow_available"] = json!(false);
    if matches!(
        approval.payload["mcp_state"].as_str(),
        Some("claimed" | "outcome_unknown")
    ) || approval.decision == Some(true) && approval.payload["mcp_lifecycle"] != 1
    {
        approval.payload["mcp_state"] = json!("outcome_unknown");
        if approval.payload["mcp_unknown_reason"].is_null() {
            approval.payload["mcp_unknown_reason"] = json!(reason);
        }
    } else {
        approval.payload["mcp_state"] = json!("cancelled");
        if approval.payload["mcp_cancel_reason"].is_null() {
            approval.payload["mcp_cancel_reason"] = json!(reason);
        }
    }
}

/// Validated arguments shared by the native permission renderer and bridge.
/// A listing keeps its optional schema selection in `arguments`, as the host
/// already expects; `tool` names only an actual tool invocation.
struct McpRequest<'a> {
    server: &'a str,
    tool: Option<&'a str>,
    arguments: Value,
}

fn mcp_request<'a>(name: &str, args: &'a Value) -> Option<McpRequest<'a>> {
    let call = match name {
        "lab_mcp_tools" => false,
        "lab_mcp_call" => true,
        _ => return None,
    };
    let fields = args.as_object()?;
    if fields.keys().any(|key| {
        let allowed = matches!(key.as_str(), "server" | "tool") || (call && key == "arguments");
        !allowed
    }) {
        return None;
    }
    let identifier = |text: &str, limit: usize| {
        !text.trim().is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
    };
    let server = fields.get("server")?.as_str()?;
    if !identifier(server, 96) {
        return None;
    }
    let selected = match fields.get("tool") {
        Some(value) => {
            let tool = value.as_str()?;
            if !identifier(tool, 256) {
                return None;
            }
            Some(tool)
        }
        None => None,
    };
    let (tool, arguments) = if call {
        let arguments = match fields.get("arguments") {
            Some(value) if value.is_object() => value.clone(),
            Some(_) => return None,
            None => json!({}),
        };
        (Some(selected?), arguments)
    } else {
        (None, selected.map_or(Value::Null, |tool| json!(tool)))
    };
    Some(McpRequest {
        server,
        tool,
        arguments,
    })
}

impl McpRequest<'_> {
    /// Every effective argument, including the call's default empty object.
    fn display_payload(&self) -> Value {
        match self.tool {
            Some(tool) => json!({
                "server": self.server,
                "tool": tool,
                "arguments": self.arguments,
            }),
            None => match self.arguments.as_str() {
                Some(tool) => json!({"server": self.server, "tool": tool}),
                None => json!({"server": self.server}),
            },
        }
    }
}

fn mcp_effective_request(approval: &crate::Approval) -> Option<Value> {
    let payload = &approval.payload;
    match payload["tool"].as_str() {
        Some(tool) => Some(json!({
            "server": payload["server"], "tool": tool, "arguments": payload["arguments"],
        })),
        None if payload["tool"].is_null() => match &payload["arguments"] {
            Value::Null => Some(json!({"server": payload["server"]})),
            Value::String(selected) => Some(json!({
                "server": payload["server"], "tool": selected,
            })),
            _ => None,
        },
        _ => None,
    }
}

fn mcp_request_approvable(approval: &crate::Approval) -> bool {
    let Some(payload) = mcp_effective_request(approval) else {
        return false;
    };
    let name = if approval.payload["tool"].is_null() {
        "lab_mcp_tools"
    } else {
        "lab_mcp_call"
    };
    mcp_request(name, &payload).is_some()
}

pub(crate) fn mcp_permission_summary(kind: &str, payload: &Value) -> Option<String> {
    let request = mcp_request(kind.strip_prefix("mcp__prismlab__")?, payload)?;
    let payload = request.display_payload();
    if !crate::engine::lab_approval_payload_safe(&payload) {
        return None;
    }
    let action = match request.tool {
        Some(_) => "请求调用按需工具服务的指定工具",
        None if request.arguments.is_string() => "请求读取按需工具服务的指定工具 schema",
        None => "请求读取按需工具服务的工具列表",
    };
    let summary = format!(
        "{action}（{kind}）\n{}\n批准本次原生请求后，Lab 另行生成 mcp_call 审批；用户批准该审批后才启动或连接服务并执行请求。",
        serde_json::to_string_pretty(&payload).ok()?,
    );
    Some(summary)
}

fn mcp_answer(id: &Value, text: String, is_error: bool) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {"content": [{"type": "text", "text": text}], "isError": is_error},
    })
}

impl ProjectController {
    fn mcp_task_query_for_id(
        &self,
        task_id: Option<&str>,
        revision: Option<u32>,
    ) -> Result<String, E> {
        let Some(task_id) = task_id else {
            return Ok(String::new());
        };
        let task_id = prismlab_domain::TaskId::new(task_id).map_err(|_| E::CorruptStore)?;
        let view = self.application.task(&task_id).map_err(crate::app_error)?;
        mcp_task_query(Some(&view.task), revision)
    }

    fn selected_mcp_version(
        &self,
        task: Option<&str>,
        run: Option<&str>,
        server: &str,
    ) -> Result<Option<String>, E> {
        let (Some(task), Some(run)) = (task, run) else {
            return Ok(None);
        };
        Ok(self
            .frozen_resource_routing(task, run)?
            .and_then(|snapshot| {
                snapshot
                    .record
                    .resources
                    .into_iter()
                    .find(|resource| {
                        resource.kind == "mcp"
                            && resource.id == server
                            && resource.status != "skipped"
                    })
                    .and_then(|resource| resource.version)
            }))
    }

    fn mcp_resource_issue(
        &self,
        server: &str,
        expected: Option<&str>,
    ) -> Result<Option<&'static str>, E> {
        let entries = self.factory.library_checked()?;
        let Some(entry) = entries
            .iter()
            .find(|entry| entry.kind == "mcp" && entry.id == server)
        else {
            return Ok(Some(
                "这个工具服务已移除，或用户未允许按需调用；本次没有执行。",
            ));
        };
        if expected.is_some_and(|version| entry.version.as_deref() != Some(version)) {
            return Ok(Some(
                "这个 MCP 的定义已在派发后改变，本 Run 冻结的版本不可用；本次没有调用新版服务。",
            ));
        }
        Ok(None)
    }

    /// `lab_mcp_tools` and `lab_mcp_call`. A refusal is answered at once; a
    /// permitted call is handed to the host. In Fine mode every action needs
    /// approval before it runs, and these calls start a program or reach a
    /// network address on the Agent's behalf: the call becomes an approval
    /// request, the Agent is told so at once, and the Lab runs the call once
    /// the user allows it (`begin_approved_mcp`, `finish_approved_mcp`).
    pub(crate) fn begin_mcp_tool(
        &mut self,
        token: &str,
        request: &Value,
    ) -> Result<crate::BridgePreparation, E> {
        let session = self.bridge_session(token)?;
        let rpc_id = request.get("id").cloned().ok_or(E::InvalidInput)?;
        if request["jsonrpc"] != "2.0" || !(rpc_id.is_string() || rpc_id.is_i64()) {
            return Err(E::InvalidInput);
        }
        let refuse = |text: &str| {
            Ok(crate::BridgePreparation::Immediate(Some(mcp_answer(
                &rpc_id,
                text.into(),
                true,
            ))))
        };
        let name = request["params"]["name"].as_str().unwrap_or_default();
        let args = &request["params"]["arguments"];
        let Some(request) = mcp_request(name, args) else {
            return refuse(match name {
                "lab_mcp_call" => {
                    "参数不符合要求：lab_mcp_call 需要 server 和 tool（非空、无控制字符，分别最多 96／256 字节）；arguments 可省略为 {}，提供时须为对象。不接受其他字段。"
                }
                _ => {
                    "参数不符合要求：lab_mcp_tools 只接受 server 和可选 tool（非空、无控制字符，分别最多 96／256 字节）。"
                }
            });
        };
        let server = request.server;
        let channel = self.channels.get(&session).ok_or(E::Forbidden)?;
        let Some(turn) = channel.turn.clone() else {
            return refuse("当前没有进行中的轮次。");
        };
        if channel.context.summary_only || self.shutdown_requested {
            return refuse("当前不能调用工具服务。");
        }
        let attempt = channel.context.attempt_id.clone();
        let expected_version = self.selected_mcp_version(
            channel
                .worker
                .as_ref()
                .map(|worker| worker.task_id.as_str()),
            channel.worker.as_ref().map(|worker| worker.run_id.as_str()),
            server,
        )?;
        let task_query = self.mcp_task_query_for_id(
            channel
                .worker
                .as_ref()
                .map(|worker| worker.task_id.as_str()),
            channel.worker.as_ref().map(|worker| worker.revision),
        )?;
        match self.mcp_resource_issue(server, expected_version.as_deref()) {
            Ok(Some(reason)) => return refuse(reason),
            Err(_) => {
                return refuse(
                    "资源目录暂时无法读取，未能核对 MCP 许可；本次没有执行，请稍后重试。",
                );
            }
            Ok(None) => {}
        }
        let fine = self.state()?.mode == crate::ControlMode::Fine;
        self.conversation.record_lab_bridge_call(
            &attempt,
            &turn,
            name,
            crate::activity_store::now_ms(),
        )?;
        if fine {
            self.request_mcp_approval(&session, &turn, request, expected_version)?;
            return Ok(crate::BridgePreparation::Immediate(Some(mcp_answer(
                &rpc_id,
                "精细模式：这次调用已提交给用户批准，还没有执行。批准后 Lab 会执行它，并把结果作为一条消息发给你；拒绝时也会告诉你。不要重复调用；可以先做不依赖它的工作，或结束本轮等待结果。".into(),
                false,
            ))));
        }
        Ok(crate::BridgePreparation::Mcp(Box::new(
            McpToolPreparation {
                rpc_id,
                session,
                turn,
                server: server.into(),
                expected_version,
                tool: request.tool.map(str::to_owned),
                arguments: request.arguments,
                workspace: self.registration.workspace.clone(),
                task_query,
            },
        )))
    }

    /// Records a Fine-mode MCP call as an approval the user decides. Oversized,
    /// sensitive or control-char arguments are shown via a redacted/truncated
    /// high-risk preview with explicit warnings while keeping allow available.
    fn request_mcp_approval(
        &mut self,
        session: &str,
        turn: &str,
        request: McpRequest<'_>,
        expected_version: Option<String>,
    ) -> Result<(), E> {
        let display_payload = request.display_payload();
        let McpRequest {
            server,
            tool,
            arguments,
        } = request;
        let channel = self.channels.get(session).ok_or(E::Forbidden)?;
        let instance = channel.context.instance.instance_id.clone();
        let worker = channel.worker.clone();
        let source = self.conversation.turn(turn)?;
        let id = crate::fresh_id("mcp-approval-")?;
        let raw_bytes = display_payload.to_string().len();
        let pretty = serde_json::to_string_pretty(&arguments).map_err(|_| E::InvalidInput)?;
        let is_oversized = raw_bytes > crate::engine::LAB_APPROVAL_DISPLAY_LIMIT
            || pretty.len() > MCP_APPROVAL_ARGUMENTS;
        let has_sensitive = crate::engine::permission_sensitive_keys(&display_payload)
            || crate::engine::value_has_sensitive_permission_text(&display_payload);
        let has_control = crate::engine::value_has_disallowed_control_char(&display_payload);
        let mut risk_warnings = Vec::new();
        if is_oversized {
            risk_warnings.push(format!(
                "请求内容共 {raw_bytes} 字节（展示文本 {} 字节），超过展示上限（仅展示截断预览）。可能危害：未展示的后半段参数可能包含额外命令、文件写入或外发操作，请确认来源可信后再批准。",
                pretty.len()
            ));
        }
        if has_sensitive {
            risk_warnings.push(
                "检测到疑似凭据或敏感信息（如密钥、令牌、环境变量或含认证信息的链接），已脱敏隐藏以防界面和日志泄露。可能危害：批准后 Lab 仍将使用原始参数调用该工具服务，可能读取、写入或向外发送真实密钥/凭据。".into(),
            );
        }
        if has_control {
            risk_warnings.push(
                "参数包含不可见控制字符（预览中已转义标出）。可能危害：不可见字符可能改变外部工具服务的解析或执行行为，造成非预期结果。".into(),
            );
        }
        let high_risk = !risk_warnings.is_empty();
        let summary = match tool {
            Some(tool) if high_risk => {
                let preview = crate::engine::render_redacted_permission_preview(
                    &arguments,
                    MCP_APPROVAL_ARGUMENTS,
                );
                format!(
                    "调用工具服务 {server} 的 {tool}（由 Lab 启动或连接该服务，可能运行程序或联网）\n高危 / 需核对：参数包含敏感内容、不可见控制字符或超出展示上限，以下为脱敏/截断预览；批准后仍将按原始参数执行。\n参数预览（已脱敏）：\n{preview}"
                )
            }
            Some(tool) => format!(
                "调用工具服务 {server} 的 {tool}（由 Lab 启动或连接该服务，可能运行程序或联网）\n参数：{pretty}"
            ),
            None => match arguments.as_str() {
                Some(selected) => {
                    let base = format!(
                        "启动或连接工具服务 {server}，读取工具 {selected} 的完整输入 schema（可能运行程序或联网）"
                    );
                    if high_risk {
                        format!("{base}\n高危 / 需核对：请核对服务与工具名称后再决定是否批准。")
                    } else {
                        base
                    }
                }
                None => {
                    let base =
                        format!("启动或连接工具服务 {server} 并列出它的工具（可能运行程序或联网）");
                    if high_risk {
                        format!("{base}\n高危 / 需核对：请核对服务名称后再决定是否批准。")
                    } else {
                        base
                    }
                }
            },
        };
        let payload = json!({
            "mcp_call": true,
            "server": server,
            "expected_resource_version": expected_version,
            "tool": tool,
            "arguments": arguments,
            "session": session,
            "turn": turn,
            "attempt": source.attempt_id,
            "revision": source.revision,
            "authorization_id": worker.as_ref().map(|worker| worker.authorization_id.clone()),
            "task": worker.as_ref().map(|worker| worker.task_id.clone()),
            "run": worker.as_ref().map(|worker| worker.run_id.clone()),
            "allow_available": true,
            "high_risk": high_risk,
            "risk_warnings": risk_warnings,
            "mcp_lifecycle": 1,
            "mcp_state": "pending",
        });
        self.conversation
            .decide(&format!("{id}-request"), None, &payload, |state| {
                state.approvals.insert(
                    id.clone(),
                    crate::Approval {
                        id: id.clone(),
                        task_id: worker.as_ref().map(|worker| worker.task_id.clone()),
                        instance_id: instance.clone(),
                        kind: "mcp_call".into(),
                        summary: summary.clone(),
                        payload: payload.clone(),
                        decision: None,
                    },
                );
                Ok(())
            })?;
        Ok(())
    }

    /// Permanent scope changes retire the old request; a pause only delays it.
    fn mcp_source_invalid(
        &self,
        approval: &crate::Approval,
        state: &crate::LabState,
    ) -> Result<Option<&'static str>, E> {
        let payload = &approval.payload;
        let session = payload["session"].as_str().ok_or(E::CorruptStore)?;
        let turn = self
            .conversation
            .turn(payload["turn"].as_str().ok_or(E::CorruptStore)?)?;
        if turn.session_id != session
            || turn.instance_id != approval.instance_id
            || turn.task_id != approval.task_id
            || turn.task_id.as_deref() != payload["task"].as_str()
            || turn.run_id.as_deref() != payload["run"].as_str()
            || payload
                .get("attempt")
                .is_some_and(|value| value != &json!(turn.attempt_id))
            || payload
                .get("revision")
                .is_some_and(|value| value != &json!(turn.revision))
        {
            return Err(E::CorruptStore);
        }
        if turn.summary_only
            || matches!(
                turn.state,
                crate::TurnState::Failed
                    | crate::TurnState::Interrupted
                    | crate::TurnState::Reconcile
                    | crate::TurnState::Abandoned
            )
        {
            return Ok(Some("发起请求的轮次未正常结束，旧请求不能继续执行。"));
        }
        if !crate::turn_errors::not_stopped(state, &turn) {
            return Ok(Some("发起请求的轮次或会话已经收到停止决定。"));
        }
        let record = self
            .application
            .session(session)
            .map_err(crate::app_error)?;
        if record.intent.instance != turn.instance_id
            || record.native_session_id.is_none()
            || !record
                .attempts
                .iter()
                .any(|attempt| attempt.id == turn.attempt_id)
        {
            return Err(E::CorruptStore);
        }
        match (turn.task_id.as_deref(), turn.run_id.as_deref()) {
            (Some(task), Some(run)) => {
                if turn.role != crate::MessageAuthor::Executor {
                    return Err(E::CorruptStore);
                }
                let task = self
                    .application
                    .task(&prismlab_domain::TaskId::new(task).map_err(|_| E::CorruptStore)?)
                    .map_err(crate::app_error)?
                    .task;
                let current = task
                    .runs()
                    .iter()
                    .find(|current| current.id.as_str() == run);
                if task.control() == prismlab_domain::TaskControl::Cancelled
                    || task.status() == prismlab_domain::TaskStatus::Completed
                    || current.is_none_or(|current| {
                        !current.is_live()
                            || current.review_closed
                            || current.instance_id.as_str() != turn.instance_id
                            || Some(current.revision_for_progress().get()) != turn.revision
                    })
                    || Some(task.current_revision().number.get()) != turn.revision
                    || record
                        .current_attempt()
                        .run_binding
                        .as_ref()
                        .is_none_or(|binding| {
                            binding.task != task.id().as_str() || binding.run != run
                        })
                {
                    return Ok(Some(
                        "原任务、Run 或要求修订已经结束或改变，旧请求不再生效。",
                    ));
                }
                let owned = task.authorizations().iter().any(|grant| {
                    Some(grant.revision.get()) == turn.revision
                        && grant.instance_id.as_str() == turn.instance_id
                        && grant.revoked.is_none()
                        && payload["authorization_id"].as_str().is_none_or(|id| grant.id.as_str() == id)
                        && (grant.used_by.as_ref().is_some_and(|id| id.as_str() == run)
                            || matches!(&grant.target, prismlab_domain::ExecutionTarget::ExistingRun(id) if id.as_str() == run))
                });
                if !owned {
                    return Ok(Some("原 Run 的本修订执行授权已失效。"));
                }
            }
            (None, None) => {
                if turn.role != crate::MessageAuthor::Coordinator
                    || record.current_attempt().run_binding.is_some()
                    || state.coordinator.as_ref().is_none_or(|coordinator| {
                        coordinator.instance_id != turn.instance_id
                            || coordinator.session_id.as_deref() != Some(session)
                    })
                {
                    return Ok(Some("发起请求的原主控会话已经改变。"));
                }
            }
            _ => return Err(E::CorruptStore),
        }
        let server = payload["server"].as_str().ok_or(E::CorruptStore)?;
        let frozen_version =
            self.selected_mcp_version(turn.task_id.as_deref(), turn.run_id.as_deref(), server)?;
        let expected = payload["expected_resource_version"]
            .as_str()
            .or(frozen_version.as_deref());
        // A transient catalogue failure delays approval; a readable catalogue
        // proving a removed permission or changed definition retires it.
        if let Ok(Some(reason)) = self.mcp_resource_issue(server, expected) {
            return Ok(Some(reason));
        }
        Ok(None)
    }

    fn mcp_call_admitted(
        &self,
        approval: &crate::Approval,
        state: &crate::LabState,
    ) -> Result<bool, E> {
        if state.control != crate::LabControl::Active
            || self.shutdown_requested
            || state.pending_handoff.is_some()
            || approval.payload["invalidated"] == true
            || approval.payload["allow_available"] != true
            || !mcp_request_approvable(approval)
            || self.mcp_source_invalid(approval, state)?.is_some()
        {
            return Ok(false);
        }
        let session = approval.payload["session"]
            .as_str()
            .ok_or(E::CorruptStore)?;
        if state
            .recovery_confirmations
            .values()
            .any(|row| row.session_id == session)
            || state
                .session_recoveries
                .values()
                .any(|row| row.request.session_id == session)
        {
            return Ok(false);
        }
        let turn = self
            .conversation
            .turn(approval.payload["turn"].as_str().ok_or(E::CorruptStore)?)?;
        if let Some(task) = &turn.task_id {
            let task = self
                .application
                .task(&prismlab_domain::TaskId::new(task).map_err(|_| E::CorruptStore)?)
                .map_err(crate::app_error)?
                .task;
            if task.control() != prismlab_domain::TaskControl::Active {
                return Ok(false);
            }
        }
        let server = approval.payload["server"].as_str().ok_or(E::CorruptStore)?;
        let frozen_version =
            self.selected_mcp_version(turn.task_id.as_deref(), turn.run_id.as_deref(), server)?;
        let expected = approval.payload["expected_resource_version"]
            .as_str()
            .or(frozen_version.as_deref());
        if !matches!(self.mcp_resource_issue(server, expected), Ok(None)) {
            return Ok(false);
        }
        if matches!(
            turn.state,
            crate::TurnState::Accepted | crate::TurnState::Running
        ) {
            return Ok(self.channels.get(session).is_some_and(|channel| {
                channel.turn.as_deref() == Some(turn.id.as_str())
                    && channel.context.attempt_id == turn.attempt_id
                    && !channel.failed
                    && !channel.closed
                    && !channel.closing
                    && !channel.stop_requested
                    && !channel.interruption_requested()
            }));
        }
        // The Agent may normally end its turn to wait for this asynchronous
        // action. A safe idle close/resume preserves the original Lab session.
        if turn.state != crate::TurnState::Completed {
            return Ok(false);
        }
        let record = self
            .application
            .session(session)
            .map_err(crate::app_error)?;
        Ok(matches!(
            record.current_attempt().state,
            prismlab_application::SessionAttemptState::Active
                | prismlab_application::SessionAttemptState::Closed
        ) && !self.channels.get(session).is_some_and(|channel| {
            !channel.closed && (channel.failed || channel.stop_requested || channel.closing)
        }) && !self
            .conversation
            .active_turns()?
            .iter()
            .any(|other| other.session_id == session && other.state == crate::TurnState::Reconcile))
    }

    pub(crate) fn mcp_stop_bindings(
        &self,
        scope: &crate::ControlScope,
    ) -> Result<Vec<crate::ControlBinding>, E> {
        let mut bindings = Vec::new();
        for approval in self
            .state()?
            .approvals
            .values()
            .filter(|approval| mcp_in_scope(approval, scope) && mcp_call_unfinished(approval))
        {
            let turn = self
                .conversation
                .turn(approval.payload["turn"].as_str().ok_or(E::CorruptStore)?)?;
            let original = crate::ControlBinding {
                session_id: turn.session_id.clone(),
                attempt_id: turn.attempt_id,
                turn_id: Some(turn.id),
            };
            if !bindings.contains(&original) {
                bindings.push(original);
            }
            // An asynchronous request may be the coordinator's only work.
            // Stop its safe idle native handle too, preserving the original
            // turn binding while making the existing recovery path usable.
            if let Some(channel) = self.channels.get(&turn.session_id)
                && !channel.closed
                && channel.context.instance.instance_id == approval.instance_id
                && match &channel.worker {
                    Some(worker) => {
                        approval.task_id.as_ref() == Some(&worker.task_id)
                            && approval.payload["run"].as_str() == Some(worker.run_id.as_str())
                    }
                    None => approval.task_id.is_none() && approval.payload["run"].is_null(),
                }
            {
                let current = crate::ControlBinding {
                    session_id: turn.session_id,
                    attempt_id: channel.context.attempt_id.clone(),
                    turn_id: channel.turn.clone(),
                };
                if !bindings.contains(&current) {
                    bindings.push(current);
                }
            }
        }
        Ok(bindings)
    }

    pub(crate) fn invalidate_mcp_turn(&mut self, turn: &str, reason: &str) -> Result<(), E> {
        self.conversation.decide(
            &format!("{turn}-mcp-ended"),
            None,
            &(turn, reason),
            |state| {
                for approval in state.approvals.values_mut() {
                    if approval.payload["turn"] == turn {
                        invalidate_mcp_approval(approval, reason, false);
                    }
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    /// The user's decision on a Fine-mode MCP call. Allowing it only records
    /// the decision; the host then runs the call without the owner lock.
    pub(crate) fn approve_mcp_call(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
    ) -> Result<(), E> {
        let state = self.state()?;
        let approval = state.approvals.get(id).cloned().ok_or(E::NotFound)?;
        if approval.kind != "mcp_call" {
            return Err(E::InvalidInput);
        }
        if self
            .conversation
            .decision_replay(command, None, &("approve", id, allow))?
        {
            if approval.decision != Some(allow) {
                return Err(E::InvalidTransition);
            }
            // A replay repairs only durable result/denial projection. It
            // neither claims a second execution nor bypasses a later pause.
            return self.reconcile_mcp_return(id);
        }
        // Legacy approvals persisted with allow_available == false cannot be
        // allowed; active requests must also still match their source turn/scope.
        if approval.decision.is_some()
            || approval.payload["invalidated"] == true
            || allow && !self.mcp_call_admitted(&approval, &state)?
        {
            return Err(E::InvalidTransition);
        }
        self.conversation
            .decide(command, None, &("approve", id, allow), |state| {
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                if approval.decision.is_some() || approval.payload["invalidated"] == true {
                    return Err(E::InvalidTransition);
                }
                approval.decision = Some(allow);
                approval.payload["mcp_lifecycle"] = json!(1);
                approval.payload["mcp_state"] = json!(if allow { "approved" } else { "denied" });
                approval.payload["mcp_decision_command"] = json!(command);
                if !allow {
                    approval.payload["decision_command"] = json!(command);
                }
                Ok(())
            })?;
        if !allow {
            self.reconcile_mcp_return(id)?;
        }
        Ok(())
    }

    /// Claims one allowed Fine-mode action durably under the owner lock.
    /// The caller carries out only a returned preparation, outside that lock.
    /// Replays, a pause and an unresolved previous claim return no preparation.
    pub fn begin_approved_mcp(&mut self, id: &str) -> Result<Option<McpToolPreparation>, E> {
        let state = self.state()?;
        let Some(approval) = state.approvals.get(id) else {
            return Ok(None);
        };
        let payload = &approval.payload;
        if approval.kind != "mcp_call"
            || approval.decision != Some(true)
            || payload["mcp_state"] != "approved"
            || payload["mcp_lifecycle"] != 1
            || !self.mcp_call_admitted(approval, &state)?
        {
            return Ok(None);
        }
        let task_revision = payload["revision"]
            .as_u64()
            .and_then(|revision| u32::try_from(revision).ok());
        let task_query = self.mcp_task_query_for_id(payload["task"].as_str(), task_revision)?;
        let prepared = McpToolPreparation {
            rpc_id: Value::String(id.into()),
            session: payload["session"].as_str().ok_or(E::CorruptStore)?.into(),
            turn: payload["turn"].as_str().ok_or(E::CorruptStore)?.into(),
            server: payload["server"].as_str().ok_or(E::CorruptStore)?.into(),
            expected_version: match payload["expected_resource_version"].as_str() {
                Some(version) => Some(version.into()),
                None => self.selected_mcp_version(
                    payload["task"].as_str(),
                    payload["run"].as_str(),
                    payload["server"].as_str().ok_or(E::CorruptStore)?,
                )?,
            },
            tool: payload["tool"].as_str().map(str::to_owned),
            arguments: payload["arguments"].clone(),
            workspace: self.registration.workspace.clone(),
            task_query,
        };
        let replay = self.conversation.decide(
            &format!("{id}-claim"),
            None,
            &("mcp_claim", id),
            |state| {
                if state.control != crate::LabControl::Active {
                    return Err(E::InvalidTransition);
                }
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                if approval.decision != Some(true)
                    || approval.payload["mcp_state"] != "approved"
                    || approval.payload["invalidated"] == true
                {
                    return Err(E::InvalidTransition);
                }
                approval.payload["mcp_state"] = json!("claimed");
                approval.payload["mcp_claimed_at_ms"] = json!(crate::activity_store::now_ms());
                Ok(())
            },
        )?;
        Ok((!replay).then_some(prepared))
    }

    /// Compatibility entry point: reading an executable preparation now
    /// consumes the same durable claim as `begin_approved_mcp`.
    pub fn approved_mcp_call(&mut self, id: &str) -> Result<Option<McpToolPreparation>, E> {
        self.begin_approved_mcp(id)
    }

    /// Saves the first bounded external outcome before queuing its original
    /// recipient's message. A pause holds delivery, not the result fact.
    pub fn finish_approved_mcp(
        &mut self,
        id: &str,
        outcome: Result<(String, bool), String>,
    ) -> Result<(), E> {
        let outcome = McpOutcome::captured(outcome);
        if let Some(pending) = self.mcp_pending_outcomes.get(id)
            && pending != &outcome
        {
            return Err(E::IdempotencyConflict);
        }
        // Capture before the first SQLite read too: a busy/failed state read
        // must not discard a result that already reached this owner.
        self.mcp_pending_outcomes.insert(id.into(), outcome.clone());
        if let Err(error) = self.persist_mcp_outcome(id, &outcome) {
            if !matches!(error, E::Busy | E::Storage) {
                // A conflicting callback cannot poison later tick repair or
                // replace the already durable first outcome.
                self.mcp_pending_outcomes.remove(id);
            }
            return Err(error);
        }
        self.mcp_pending_outcomes.remove(id);
        self.reconcile_mcp_return(id)
    }

    fn persist_mcp_outcome(&mut self, id: &str, outcome: &McpOutcome) -> Result<(), E> {
        self.conversation
            .decide(&format!("{id}-outcome"), None, &(id, outcome), |state| {
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                if approval.kind != "mcp_call" || approval.decision != Some(true) {
                    return Err(E::InvalidTransition);
                }
                if !matches!(
                    approval.payload["mcp_state"].as_str(),
                    Some("claimed" | "outcome_unknown")
                ) {
                    return Err(E::InvalidTransition);
                }
                approval.payload["mcp_outcome"] = json!(outcome);
                approval.payload["mcp_state"] = json!(if outcome.unknown {
                    "outcome_unknown"
                } else {
                    "result_saved"
                });
                approval.payload["mcp_returned"] = json!(false);
                Ok(())
            })?;
        Ok(())
    }

    /// No network work occurs here. A saved outcome, denial or cancellation
    /// keeps retrying only its idempotent message projection.
    fn reconcile_mcp_return(&mut self, id: &str) -> Result<(), E> {
        let state = self.state()?;
        let approval = state.approvals.get(id).cloned().ok_or(E::NotFound)?;
        let payload = &approval.payload;
        let (suffix, flag, text, outcome) = if payload["mcp_outcome"].is_object() {
            let outcome: McpOutcome = serde_json::from_value(payload["mcp_outcome"].clone())
                .map_err(|_| E::CorruptStore)?;
            (
                "result",
                "mcp_returned",
                outcome.message(&approval),
                Some(outcome.unknown),
            )
        } else {
            match payload["mcp_state"].as_str() {
                Some("denied") => (
                    "denied",
                    "mcp_returned",
                    crate::approval_reason::denial_text(
                        &approval,
                        "用户没有批准这次工具服务调用（精细模式），它没有执行。可以换一种方法，或在结果里说明缺少这一步。",
                    ),
                    None,
                ),
                Some("cancelled") => (
                    "cancelled",
                    "mcp_returned",
                    format!(
                        "工具服务请求在执行前失效，没有执行。原因：{}",
                        payload["mcp_cancel_reason"]
                            .as_str()
                            .ok_or(E::CorruptStore)?
                    ),
                    None,
                ),
                Some("outcome_unknown") => (
                    "unknown",
                    "mcp_unknown_notified",
                    format!(
                        "这次工具服务调用已领取，但没有保存确定结果，执行及副作用需要核对；Lab 不会再次领取或重放原请求。原因：{}",
                        payload["mcp_unknown_reason"]
                            .as_str()
                            .ok_or(E::CorruptStore)?
                    ),
                    None,
                ),
                _ => return Ok(()),
            }
        };
        if payload[flag] == true || state.pending_handoff.is_some() {
            return Ok(());
        }
        self.mcp_approval_message(&approval, suffix, text.clone())?;
        self.conversation.decide(
            &format!("{id}-{suffix}-queued"),
            None,
            &(id, suffix, &text),
            |state| {
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                approval.payload[flag] = json!(true);
                if outcome == Some(false) {
                    approval.payload["mcp_state"] = json!("returned");
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub(crate) fn reconcile_mcp_calls_on_open(&mut self) -> Result<(), E> {
        let mut unknown = Vec::new();
        for approval in self
            .state()?
            .approvals
            .values()
            .filter(|a| a.kind == "mcp_call")
        {
            if approval.payload["mcp_outcome"].is_object() {
                continue;
            }
            let phase = approval.payload["mcp_state"].as_str();
            let lost_claim = phase == Some("claimed")
                || phase == Some("approved") && approval.payload["mcp_lifecycle"] != 1;
            let lost_legacy_return = if phase == Some("ran") {
                match self
                    .conversation
                    .message(&format!("{}-result", approval.id))
                {
                    Ok(_) => false,
                    Err(E::NotFound) => true,
                    Err(error) => return Err(error),
                }
            } else {
                false
            };
            if lost_claim || lost_legacy_return {
                unknown.push(approval.id.clone());
            }
        }
        if !unknown.is_empty() {
            self.conversation.decide(
                &crate::fresh_id("mcp-reopen-")?,
                None,
                &unknown,
                |state| {
                    for id in &unknown {
                        let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                        approval.payload["mcp_state"] = json!("outcome_unknown");
                        approval.payload["allow_available"] = json!(false);
                        if approval.payload["mcp_unknown_reason"].is_null() {
                            approval.payload["mcp_unknown_reason"] =
                                json!("原 Lab owner 已结束，原调用的结果或回流记录未保存。");
                        }
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    pub(crate) fn reconcile_mcp_calls(&mut self) -> Result<(), E> {
        for (id, outcome) in self.mcp_pending_outcomes.clone() {
            self.persist_mcp_outcome(&id, &outcome)?;
            self.mcp_pending_outcomes.remove(&id);
        }
        let approvals = self.state()?.approvals;
        for (id, approval) in approvals.into_iter().filter(|(_, a)| a.kind == "mcp_call") {
            if approval.payload["invalidated"] != true
                && (approval.decision.is_none() || approval.payload["mcp_state"] == "approved")
                && let Some(reason) = self.mcp_source_invalid(&approval, &self.state()?)?
            {
                self.conversation.decide(
                    &format!("{id}-scope-invalidated"),
                    None,
                    &(id.as_str(), reason),
                    |state| {
                        invalidate_mcp_approval(
                            state.approvals.get_mut(&id).ok_or(E::NotFound)?,
                            reason,
                            false,
                        );
                        Ok(())
                    },
                )?;
            }
            self.reconcile_mcp_return(&id)?;
        }
        Ok(())
    }

    fn mcp_approval_message(
        &mut self,
        approval: &crate::Approval,
        suffix: &str,
        text: String,
    ) -> Result<(), E> {
        let id = format!("{}-{suffix}", approval.id);
        let run = approval.payload["run"].as_str().map(str::to_owned);
        self.conversation.append(crate::ChatMessage {
            id,
            sequence: 0,
            author: crate::MessageAuthor::Lab,
            instance_id: None,
            task_id: approval.payload["task"].as_str().map(str::to_owned),
            run_id: run.clone(),
            kind: crate::MessageKind::Status,
            text,
            delivery: crate::MessageDelivery::Queued,
            turn_id: None,
            recipient: Some(approval.instance_id.clone()),
            source_outbox: None,
            target_run: run,
        })?;
        Ok(())
    }

    /// The answer to a prepared MCP call: the text the host obtained, or why
    /// it could not. A turn that ended meanwhile gets no late result.
    pub fn finish_mcp_tool(
        &mut self,
        prepared: &McpToolPreparation,
        outcome: Result<(String, bool), String>,
    ) -> Value {
        let current = self
            .channels
            .get(&prepared.session)
            .is_some_and(|channel| channel.turn.as_deref() == Some(prepared.turn.as_str()));
        if !current {
            return mcp_answer(
                &prepared.rpc_id,
                "发起这次调用的轮次已经结束，结果没有送达。".into(),
                true,
            );
        }
        match outcome {
            Ok((text, is_error)) => mcp_answer(&prepared.rpc_id, text, is_error),
            Err(reason) => mcp_answer(&prepared.rpc_id, reason, true),
        }
    }

    /// Read-only projection of one Run's frozen resource-routing record,
    /// routing message delivery state, and actual Run-scoped on-demand
    /// Skill/MCP usage. Never exposes Skill `injections` bodies.
    pub fn run_resource_routing(
        &self,
        task_id: &str,
        run_id: &str,
    ) -> Result<Option<RunResourceRoutingView>, E> {
        let Some(record) = self.frozen_resource_routing_record(task_id, run_id)? else {
            return Ok(None);
        };
        let delivery = self.run_resource_routing_delivery(task_id, run_id)?;
        let state = self.state()?;
        let usage = self.run_resource_usage(&state, task_id, run_id, &record)?;
        let evidence = self.conversation.run_tool_evidence(task_id, run_id)?;
        // Never carry an older process's bridge forward over a cold resume
        // whose latest attempt has no projection yet.
        let latest_attempt = evidence.as_ref().and_then(|value| value.attempts.last());
        let bridge_provided = latest_attempt.and_then(|attempt| {
            attempt
                .evidence
                .projection
                .as_ref()
                .and_then(|projection| projection.configuration.lab_bridge)
                .map(|bridge| bridge == prismlab_host::LabBridgeProjection::Configured)
        });
        let resources = record
            .resources
            .into_iter()
            .map(|item| {
                let body_delivered = if item.kind != "skill" || item.status != "injected" {
                    Some(false)
                } else {
                    match delivery.as_deref() {
                        Some("accepted" | "processed") => Some(true),
                        Some("queued" | "writing" | "failed") => Some(false),
                        _ => None,
                    }
                };
                RunRoutedResourceView {
                    selection_feasible: item.selection_feasible,
                    on_demand_available: item.on_demand_available,
                    body_delivered,
                    mcp_bridge_provided: if item.kind == "mcp" && item.status != "skipped" {
                        bridge_provided
                    } else {
                        Some(false)
                    },
                    actual_use: usage
                        .iter()
                        .filter(|event| event.resource_id == item.id && event.kind == item.kind)
                        .cloned()
                        .collect(),
                    content_digest: item.content_digest,
                    content_bytes: item.content_bytes,
                    id: item.id,
                    kind: item.kind,
                    name: item.name,
                    version: item.version,
                    source: item.source,
                    reason: item.reason,
                    status: item.status,
                    detail: item.detail,
                }
            })
            .collect();
        Ok(Some(RunResourceRoutingView {
            mode: record.mode,
            selection_method: record.selection_method,
            selected_at_ms: record.selected_at_ms,
            executor_capabilities: record.executor_capabilities,
            bridge_attempt_id: latest_attempt.map(|attempt| attempt.attempt_id.clone()),
            revision: u64::from(record.revision),
            delivery,
            notice: record.notice,
            resources,
            usage,
        }))
    }

    fn frozen_resource_routing_record(
        &self,
        task_id: &str,
        run_id: &str,
    ) -> Result<Option<ResourceRoutingRecord>, E> {
        #[derive(serde::Deserialize)]
        struct RecordOnly {
            record: ResourceRoutingRecord,
        }
        let id = resource_routing_snapshot_id(run_id);
        match self
            .conversation
            .tool_result(&id, &json!({"task_id": task_id, "run_id": run_id}))?
        {
            Some(value) => serde_json::from_value::<RecordOnly>(value)
                .map(|wrapper| Some(wrapper.record))
                .map_err(|_| E::CorruptStore),
            None => Ok(None),
        }
    }

    fn run_resource_routing_delivery(
        &self,
        task_id: &str,
        run_id: &str,
    ) -> Result<Option<String>, E> {
        #[derive(serde::Deserialize)]
        struct AssignmentRef {
            id: String,
        }
        #[derive(serde::Deserialize)]
        struct DispatchInputRef {
            assignment: AssignmentRef,
            resources: bool,
        }
        if let Some(input) = self
            .conversation
            .control_record::<DispatchInputRef>("run_dispatch_input", run_id)?
            && input.resources
            && let Some(call) = input.assignment.id.strip_suffix("-assignment")
        {
            let resource_id = format!("{call}-resources");
            if let Some(delivery) = self.conversation.message_delivery_by_id(&resource_id)? {
                return Ok(Some(delivery));
            }
        }
        self.conversation
            .run_resource_routing_delivery(task_id, run_id)
    }

    fn run_resource_usage(
        &self,
        state: &crate::LabState,
        task_id: &str,
        run_id: &str,
        record: &ResourceRoutingRecord,
    ) -> Result<Vec<RunResourceUsageView>, E> {
        let mut selected = BTreeSet::new();
        for resource in &record.resources {
            if resource.status != "skipped" {
                selected.insert((resource.kind.as_str(), resource.id.as_str()));
            }
        }

        // Count Fine-mode `mcp_call` approvals for this exact `(task_id, run_id)`
        // keyed by `(turn_id, server, tool)` so the immediate `Completed` native
        // tool-call acknowledgement ("精细模式：这次调用已提交给用户批准...")
        // is not double-counted or misrepresented as succeeded.
        let mut fine_approvals: Vec<&crate::Approval> = Vec::new();
        let mut fine_counts: BTreeMap<(String, String, Option<String>), usize> = BTreeMap::new();
        for approval in state.approvals.values() {
            if approval.kind != "mcp_call"
                || approval.task_id.as_deref() != Some(task_id)
                || approval.payload["run"].as_str() != Some(run_id)
            {
                continue;
            }
            let Some(server) = approval.payload["server"]
                .as_str()
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            let turn = approval.payload["turn"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let tool = approval.payload["tool"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            *fine_counts
                .entry((turn, server.to_owned(), tool))
                .or_default() += 1;
            fine_approvals.push(approval);
        }

        let mut entries: Vec<RunResourceUsageView> = Vec::new();
        let mut index: BTreeMap<(String, String, String, String), usize> = BTreeMap::new();
        let mut record_event = |resource_id: String,
                                kind: &'static str,
                                operation: &'static str,
                                tool_name: String,
                                status: &'static str,
                                execution_state: &'static str,
                                detail: Option<String>| {
            let key = (
                resource_id.clone(),
                kind.to_owned(),
                operation.to_owned(),
                tool_name.clone(),
            );
            if let Some(&pos) = index.get(&key) {
                let item = &mut entries[pos];
                item.calls = item.calls.saturating_add(1);
                if execution_state == "succeeded" {
                    item.succeeded_calls = item.succeeded_calls.saturating_add(1);
                }
                item.execution_state = Some(
                    merge_execution_state(
                        item.execution_state.as_deref().unwrap_or("unknown"),
                        execution_state,
                    )
                    .into(),
                );
                let next_status = merge_usage_status(&item.status, status);
                if next_status != item.status || detail.is_some() {
                    // Keep active/awaiting detail ahead of older terminal details.
                    if next_status == status && (detail.is_some() || item.status != status) {
                        item.detail = detail;
                    }
                    item.status = next_status.to_owned();
                }
            } else {
                let selected_initially = selected.contains(&(kind, resource_id.as_str()));
                index.insert(key, entries.len());
                entries.push(RunResourceUsageView {
                    resource_id,
                    kind: kind.to_owned(),
                    operation: Some(operation.into()),
                    execution_state: Some(execution_state.into()),
                    succeeded_calls: u32::from(execution_state == "succeeded"),
                    tool_name,
                    status: status.to_owned(),
                    calls: 1,
                    detail,
                    selected_initially,
                });
            }
        };

        for activity in self.conversation.run_lab_tool_activities(task_id, run_id)? {
            let canonical = activity
                .tool_name
                .strip_prefix("mcp__prismlab__")
                .or_else(|| activity.tool_name.strip_prefix("prismlab_"))
                .unwrap_or(activity.tool_name.as_str());
            match canonical {
                "lab_skill" => {
                    let Some(skill_id) = activity_field(&activity, "标识")
                        .or_else(|| non_truncated_summary(&activity))
                    else {
                        continue;
                    };
                    let status = activity_usage_status(activity.status);
                    let file = activity_field(&activity, "文件");
                    let detail = match activity.status {
                        crate::ActivityStatus::Failed => activity_error_detail(&activity),
                        crate::ActivityStatus::Unresolved => {
                            Some("轮次结束时未收到 Skill 读取结果。".into())
                        }
                        crate::ActivityStatus::Declined => Some("用户拒绝了此次读取请求。".into()),
                        _ => file
                            .filter(|file| *file != "SKILL.md")
                            .map(|file| format!("文件 {file}")),
                    };
                    record_event(
                        skill_id.to_owned(),
                        "skill",
                        "lab_skill",
                        "lab_skill".into(),
                        status,
                        status,
                        detail,
                    );
                }
                "lab_mcp_tools" => {
                    let Some(server) = activity_field(&activity, "工具服务")
                        .or_else(|| non_truncated_summary(&activity))
                    else {
                        continue;
                    };
                    if activity.status == crate::ActivityStatus::Completed {
                        let key = (activity.turn_id.clone(), server.to_owned(), None);
                        if let Some(remaining) = fine_counts.get_mut(&key)
                            && *remaining > 0
                        {
                            *remaining -= 1;
                            continue;
                        }
                    }
                    let status = activity_usage_status(activity.status);
                    let detail = match activity.status {
                        crate::ActivityStatus::Failed => activity_error_detail(&activity),
                        crate::ActivityStatus::Unresolved => {
                            Some("轮次结束时未收到工具列表结果。".into())
                        }
                        crate::ActivityStatus::Declined => {
                            Some("用户拒绝了此次工具列表请求。".into())
                        }
                        _ => activity_field(&activity, "工具")
                            .map(|tool| format!("读取工具 schema：{tool}")),
                    };
                    record_event(
                        server.to_owned(),
                        "mcp",
                        "lab_mcp_tools",
                        "lab_mcp_tools".into(),
                        status,
                        status,
                        detail,
                    );
                }
                "lab_mcp_call" => {
                    let Some(server) = activity_field(&activity, "工具服务") else {
                        continue;
                    };
                    let called_tool = activity_field(&activity, "工具")
                        .or_else(|| non_truncated_summary(&activity));
                    if activity.status == crate::ActivityStatus::Completed {
                        let key = (
                            activity.turn_id.clone(),
                            server.to_owned(),
                            called_tool.map(str::to_owned),
                        );
                        if let Some(remaining) = fine_counts.get_mut(&key)
                            && *remaining > 0
                        {
                            *remaining -= 1;
                            continue;
                        }
                    }
                    let status = activity_usage_status(activity.status);
                    let detail = match activity.status {
                        crate::ActivityStatus::Failed => activity_error_detail(&activity),
                        crate::ActivityStatus::Unresolved => {
                            Some("轮次结束时未收到工具调用结果。".into())
                        }
                        crate::ActivityStatus::Declined => {
                            Some("用户拒绝了此次工具调用请求。".into())
                        }
                        _ => None,
                    };
                    record_event(
                        server.to_owned(),
                        "mcp",
                        "lab_mcp_call",
                        called_tool.unwrap_or("lab_mcp_call").to_owned(),
                        status,
                        status,
                        detail,
                    );
                }
                _ => {}
            }
        }

        for approval in fine_approvals {
            let Some(server) = approval.payload["server"]
                .as_str()
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            let tool = approval.payload["tool"]
                .as_str()
                .filter(|value| !value.is_empty());
            let tool_name = tool.unwrap_or("lab_mcp_tools").to_owned();
            let (status, detail) = mcp_approval_usage_status(approval);
            record_event(
                server.to_owned(),
                "mcp",
                if tool.is_some() {
                    "lab_mcp_call"
                } else {
                    "lab_mcp_tools"
                },
                tool_name,
                status,
                mcp_approval_execution_state(approval),
                detail,
            );
        }

        Ok(entries)
    }
}

/// One routed Skill or MCP entry projected onto `Run.resource_routing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunRoutedResourceView {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub version: Option<String>,
    pub source: Option<String>,
    pub reason: String,
    pub status: String,
    pub detail: Option<String>,
    #[serde(default)]
    pub selection_feasible: Option<bool>,
    #[serde(default)]
    pub on_demand_available: Option<bool>,
    /// Full inline body plus accepted/processed routing input. None means the
    /// input receipt is missing or requires reconciliation; it is not success.
    #[serde(default)]
    pub body_delivered: Option<bool>,
    /// Latest attempt's actual Lab bridge launch projection for a routed MCP.
    /// This does not mean an external MCP server connected or was invoked.
    #[serde(default)]
    pub mcp_bridge_provided: Option<bool>,
    /// Run-scoped requests and outcomes for this exact resource. An approval
    /// request and a tool-list lookup remain separate from a tool invocation.
    #[serde(default)]
    pub actual_use: Vec<RunResourceUsageView>,
    #[serde(default)]
    pub content_digest: Option<String>,
    #[serde(default)]
    pub content_bytes: Option<u64>,
}

/// Aggregated actual Run-scoped on-demand Skill/MCP invocation fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunResourceUsageView {
    pub resource_id: String,
    pub kind: String,
    pub tool_name: String,
    /// lab_skill, lab_mcp_tools (discovery), or lab_mcp_call (invocation).
    #[serde(default)]
    pub operation: Option<String>,
    /// Separates waiting/approved/claimed Fine requests from confirmed results;
    /// `status` remains the legacy compact lifecycle grouping.
    #[serde(default)]
    pub execution_state: Option<String>,
    #[serde(default)]
    pub succeeded_calls: u32,
    pub status: String,
    pub calls: u32,
    pub detail: Option<String>,
    pub selected_initially: bool,
}

/// Independent selection, full-body delivery, bridge provision and on-demand
/// usage facts on `dto::Run`, stripped of Skill markdown bodies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunResourceRoutingView {
    pub mode: String,
    pub selection_method: Option<String>,
    pub selected_at_ms: Option<u64>,
    #[serde(default)]
    pub executor_capabilities: Option<ResourceExecutorCapabilities>,
    #[serde(default)]
    pub bridge_attempt_id: Option<String>,
    pub revision: u64,
    pub delivery: Option<String>,
    pub notice: Option<String>,
    pub resources: Vec<RunRoutedResourceView>,
    pub usage: Vec<RunResourceUsageView>,
}

/// Compact resource routing + usage summary projected onto `WorkerCard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkerResourceSummary {
    pub mode: String,
    pub skill_count: u32,
    pub injected_count: u32,
    #[serde(default)]
    pub body_delivered_count: u32,
    pub deferred_count: u32,
    pub failed_count: u32,
    pub mcp_count: u32,
    #[serde(default)]
    pub mcp_bridge_provided_count: u32,
    #[serde(default)]
    pub skipped_count: u32,
    /// Legacy service activity count (including tool-list lookup/running work).
    pub mcp_used_count: u32,
    /// Servers with at least one confirmed successful lab_mcp_call.
    #[serde(default)]
    pub mcp_succeeded_count: u32,
    pub skill_read_count: u32,
    pub has_notice: bool,
}

impl RunResourceRoutingView {
    pub fn worker_summary(&self) -> WorkerResourceSummary {
        let mut skill_count = 0u32;
        let mut injected_count = 0u32;
        let mut deferred_count = 0u32;
        let mut failed_count = 0u32;
        let mut mcp_count = 0u32;
        let mut body_delivered_count = 0u32;
        let mut mcp_bridge_provided_count = 0u32;
        let mut skipped_count = 0u32;
        for resource in &self.resources {
            if resource.status == "skipped" {
                skipped_count = skipped_count.saturating_add(1);
                continue;
            }
            if resource.status == "failed" {
                failed_count = failed_count.saturating_add(1);
            }
            match resource.kind.as_str() {
                "skill" => {
                    skill_count = skill_count.saturating_add(1);
                    if resource.status == "injected" {
                        injected_count = injected_count.saturating_add(1);
                    } else if resource.status == "deferred" {
                        deferred_count = deferred_count.saturating_add(1);
                    }
                    if resource.body_delivered == Some(true) {
                        body_delivered_count = body_delivered_count.saturating_add(1);
                    }
                }
                "mcp" => {
                    mcp_count = mcp_count.saturating_add(1);
                    if resource.mcp_bridge_provided == Some(true) {
                        mcp_bridge_provided_count = mcp_bridge_provided_count.saturating_add(1);
                    }
                }
                _ => {}
            }
        }
        let mut mcp_used = BTreeSet::new();
        let mut mcp_succeeded = BTreeSet::new();
        let mut skill_read = BTreeSet::new();
        for item in &self.usage {
            if item.kind == "mcp" && matches!(item.status.as_str(), "running" | "succeeded") {
                mcp_used.insert(item.resource_id.as_str());
            }
            if item.kind == "mcp"
                && item.operation.as_deref() == Some("lab_mcp_call")
                && item.succeeded_calls > 0
            {
                mcp_succeeded.insert(item.resource_id.as_str());
            } else if item.kind == "skill" && item.status == "succeeded" {
                skill_read.insert(item.resource_id.as_str());
            }
        }
        WorkerResourceSummary {
            mode: self.mode.clone(),
            skill_count,
            injected_count,
            body_delivered_count,
            deferred_count,
            failed_count,
            mcp_count,
            mcp_bridge_provided_count,
            skipped_count,
            mcp_used_count: u32::try_from(mcp_used.len()).unwrap_or(u32::MAX),
            mcp_succeeded_count: u32::try_from(mcp_succeeded.len()).unwrap_or(u32::MAX),
            skill_read_count: u32::try_from(skill_read.len()).unwrap_or(u32::MAX),
            has_notice: self.notice.is_some(),
        }
    }
}

fn activity_field<'a>(activity: &'a crate::ActivityRecord, label: &str) -> Option<&'a str> {
    activity
        .input
        .iter()
        .find(|field| !field.hidden && field.label == label)
        .and_then(|field| field.value.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn non_truncated_summary(activity: &crate::ActivityRecord) -> Option<&str> {
    let summary = activity.summary.trim();
    (!summary.is_empty() && !summary.ends_with('…')).then_some(summary)
}

fn activity_usage_status(status: crate::ActivityStatus) -> &'static str {
    match status {
        crate::ActivityStatus::Pending
        | crate::ActivityStatus::Started
        | crate::ActivityStatus::OutputOnly => "running",
        crate::ActivityStatus::AwaitingApproval => "awaiting_approval",
        crate::ActivityStatus::Completed => "succeeded",
        crate::ActivityStatus::Declined => "denied",
        crate::ActivityStatus::Failed | crate::ActivityStatus::Unresolved => "failed",
    }
}

fn merge_usage_status<'a>(existing: &'a str, next: &'static str) -> &'a str {
    if existing == "awaiting_approval" || next == "awaiting_approval" {
        return "awaiting_approval";
    }
    if existing == "running" || next == "running" {
        return "running";
    }
    next
}

fn merge_execution_state<'a>(existing: &'a str, next: &'static str) -> &'a str {
    for active in ["awaiting_approval", "approved", "claimed", "running"] {
        if existing == active || next == active {
            return active;
        }
    }
    next
}

fn mcp_approval_execution_state(approval: &crate::Approval) -> &'static str {
    let payload = &approval.payload;
    if payload["mcp_outcome"].is_object() {
        return if payload["mcp_outcome"]["unknown"] == true {
            "outcome_unknown"
        } else if payload["mcp_outcome"]["is_error"] == true {
            "failed"
        } else {
            "succeeded"
        };
    }
    match payload["mcp_state"].as_str() {
        Some("denied") => "denied",
        Some("cancelled") => "cancelled",
        Some("outcome_unknown") => "outcome_unknown",
        Some("claimed") => "claimed",
        // Historical phase markers without the saved outcome establish no
        // successful result; keep the legacy status separate from new counts.
        Some("returned" | "result_saved" | "ran") => "outcome_unknown",
        _ if payload["invalidated"] == true => "cancelled",
        Some("approved") => "approved",
        _ => match approval.decision {
            Some(false) => "denied",
            Some(true) => "approved",
            None => "awaiting_approval",
        },
    }
}

fn short_detail(text: &str) -> String {
    let trimmed = text.trim();
    let first = trimmed.lines().next().unwrap_or("").trim();
    let mut out = first.chars().take(240).collect::<String>();
    if first.chars().count() > 240 || trimmed.lines().skip(1).any(|line| !line.trim().is_empty()) {
        out.push('…');
    }
    out
}

fn activity_error_detail(activity: &crate::ActivityRecord) -> Option<String> {
    let output = activity.output.as_ref()?;
    let preview = output.preview(512);
    let trimmed = preview.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed)
        && let Some(message) = value["message"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
    {
        return Some(short_detail(message));
    }
    Some(short_detail(trimmed))
}

fn mcp_approval_usage_status(approval: &crate::Approval) -> (&'static str, Option<String>) {
    let payload = &approval.payload;
    if payload["mcp_outcome"].is_object() {
        let unknown = payload["mcp_outcome"]["unknown"] == true;
        let is_error = payload["mcp_outcome"]["is_error"] == true;
        let text = payload["mcp_outcome"]["text"]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .map(short_detail);
        if unknown || is_error {
            return (
                "failed",
                text.or_else(|| {
                    Some(if unknown {
                        "工具服务调用结果未知，需要核对副作用。".into()
                    } else {
                        "工具服务报告了错误。".into()
                    })
                }),
            );
        }
        return ("succeeded", None);
    }
    match payload["mcp_state"].as_str() {
        Some("pending") if approval.decision.is_none() && payload["invalidated"] != true => {
            ("awaiting_approval", Some("等待用户批准调用。".into()))
        }
        Some("approved") => ("running", Some("已批准，等待 Lab 领取执行。".into())),
        Some("claimed") => ("running", Some("Lab 已领取请求，执行结果待确认。".into())),
        Some("denied") => ("denied", Some("用户拒绝了此次工具服务调用。".into())),
        Some("cancelled") => (
            "failed",
            payload["mcp_cancel_reason"]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .map(short_detail)
                .or_else(|| Some("工具服务请求在执行前失效。".into())),
        ),
        Some("outcome_unknown") => (
            "failed",
            payload["mcp_unknown_reason"]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .map(short_detail)
                .or_else(|| Some("工具服务调用结果未知，需要核对副作用。".into())),
        ),
        Some("returned" | "result_saved" | "ran") => ("succeeded", None),
        _ => match approval.decision {
            Some(false) => ("denied", Some("用户拒绝了此次工具服务调用。".into())),
            Some(true) => ("running", Some("已批准，等待执行结果。".into())),
            None if payload["invalidated"] == true => {
                ("failed", Some("工具服务请求已失效。".into()))
            }
            None => ("awaiting_approval", Some("等待用户批准调用。".into())),
        },
    }
}

#[cfg(test)]
mod mcp_task_query_tests {
    use super::*;

    #[test]
    fn task_query_uses_bound_revision_and_is_bounded() {
        let mut task = prismlab_domain::Task::new(
            prismlab_domain::ProjectId::new("project-1").unwrap(),
            prismlab_domain::TaskId::new("task-1").unwrap(),
            None,
            prismlab_domain::TaskRequirements::new(
                "Search MCP documentation",
                "Find the API entry points and relevant implementation details.",
                vec!["A concise API summary".into()],
                vec!["Cite the matching documentation and implementation".into()],
            )
            .unwrap(),
        );
        let query = mcp_task_query(Some(&task), Some(1)).unwrap();
        assert!(query.contains("Goal: Search MCP documentation"));
        assert!(query.contains("Work scope: Find the API entry points"));
        assert!(query.contains("Acceptance criteria: Cite the matching documentation"));
        assert!(mcp_task_query(None, None).unwrap().is_empty());

        task.revise(
            prismlab_domain::RevisionNumber::new(1).unwrap(),
            prismlab_domain::TaskRequirements::new(
                "Analyze unrelated weather tools",
                "Compare forecast parameters",
                vec!["A weather summary".into()],
                vec!["Explain the forecast fields".into()],
            )
            .unwrap(),
            "The task changed",
        )
        .unwrap();
        assert!(
            mcp_task_query(Some(&task), Some(1))
                .unwrap()
                .contains("Goal: Search MCP documentation")
        );
        assert!(
            mcp_task_query(Some(&task), Some(2))
                .unwrap()
                .contains("Goal: Analyze unrelated weather tools")
        );

        let long_task = prismlab_domain::Task::new(
            prismlab_domain::ProjectId::new("project-1").unwrap(),
            prismlab_domain::TaskId::new("task-long").unwrap(),
            None,
            prismlab_domain::TaskRequirements::new(
                "Search MCP ".repeat(400),
                "A bounded scope",
                vec!["A result".into()],
                vec!["A criterion".into()],
            )
            .unwrap(),
        );
        assert_eq!(
            mcp_task_query(Some(&long_task), Some(1))
                .unwrap()
                .chars()
                .count(),
            MCP_TASK_QUERY_CHARS
        );
    }
}
