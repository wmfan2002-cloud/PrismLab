//! Lossless `.drawio` (`mxGraphModel` XML) codec, workspace safety checks,
//! structured graph-operation engine, deterministic layered layout, and Lab
//! tool descriptors for PrismLab's built-in Diagram Studio.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    CollaborationError as E,
    material_files::{linked, normalized_relative, protected_path},
};

/// Maximum raw `.drawio` / `.drawio.xml` file size accepted on read or write.
pub const MAX_DIAGRAM_BYTES: usize = 4 * 1024 * 1024;
/// Maximum decompressed byte length allowed when inflating compressed desktop
/// draw.io `<diagram>` payloads (defends against zip bombs).
const MAX_DECOMPRESSED_BYTES: usize = 8 * 1024 * 1024;
const MAX_LIST_LIMIT: usize = 200;
const MAX_WALK_FILES: usize = 20_000;
const MAX_WALK_DEPTH: usize = 48;
const MAX_PAGES: usize = 64;
const MAX_CELLS_PER_PAGE: usize = 5_000;
const MAX_OPS_PER_CALL: usize = 256;
const MAX_XML_DEPTH: usize = 64;
const MAX_PATH_BYTES: usize = 1024;
const MAX_ID_BYTES: usize = 128;
const MAX_COORD: f64 = 1_000_000.0;
const MAX_DIMENSION: f64 = 20_000.0;
const DEFAULT_GROUP_PADDING: f64 = 28.0;
const SWIMLANE_HEADER_HEIGHT: f64 = 32.0;
const CONTAINER_HEADER_HEIGHT: f64 = 24.0;

// ---------------------------------------------------------------------------
// Public Data Model
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagramShape {
    #[default]
    Rectangle,
    Rounded,
    Ellipse,
    Diamond,
    Cylinder,
    Actor,
    Cloud,
    Container,
    Swimlane,
    Note,
}

impl DiagramShape {
    fn default_size(self) -> (f64, f64) {
        match self {
            Self::Rectangle | Self::Rounded => (160.0, 64.0),
            Self::Ellipse => (140.0, 72.0),
            Self::Diamond => (140.0, 80.0),
            Self::Cylinder => (120.0, 90.0),
            Self::Actor => (60.0, 100.0),
            Self::Cloud => (160.0, 90.0),
            Self::Container | Self::Swimlane => (320.0, 220.0),
            Self::Note => (180.0, 100.0),
        }
    }

    fn is_group(self) -> bool {
        matches!(self, Self::Container | Self::Swimlane)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeRouting {
    #[default]
    Orthogonal,
    Curved,
    Straight,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    #[default]
    Container,
    Swimlane,
}

impl GroupKind {
    fn into_shape(self) -> DiagramShape {
        match self {
            Self::Container => DiagramShape::Container,
            Self::Swimlane => DiagramShape::Swimlane,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutDirection {
    #[default]
    #[serde(rename = "LR", alias = "lr", alias = "horizontal")]
    LR,
    #[serde(rename = "TB", alias = "tb", alias = "vertical")]
    TB,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagramPageSummary {
    pub id: String,
    pub name: String,
    pub node_count: usize,
    pub edge_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
    pub shape: DiagramShape,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub parent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_color: Option<String>,
    pub dashed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rounded: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramEdge {
    pub id: String,
    pub source: String,
    pub target: String,
    pub label: String,
    pub routing: EdgeRouting,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_arrow: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_arrow: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    pub dashed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waypoints: Vec<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramModel {
    pub page_id: String,
    pub page_name: String,
    pub pages: Vec<DiagramPageSummary>,
    pub nodes: Vec<DiagramNode>,
    pub edges: Vec<DiagramEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagramListEntry {
    pub path: String,
    pub byte_length: u64,
    pub modified_ms: u64,
    pub etag: String,
    pub page_count: usize,
    pub pages: Vec<DiagramPageSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramReadOutput {
    pub path: String,
    pub etag: String,
    pub modified_ms: u64,
    pub byte_length: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xml: Option<String>,
    pub model: DiagramModel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramWriteOutput {
    pub path: String,
    pub etag: String,
    pub modified_ms: u64,
    pub byte_length: u64,
    pub created: bool,
    pub xml: String,
    pub model: DiagramModel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagramRenameOutput {
    pub old_path: String,
    pub path: String,
    pub etag: String,
    pub modified_ms: u64,
    pub byte_length: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddNodeSpec {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub shape: Option<DiagramShape>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub fill: Option<String>,
    #[serde(default)]
    pub stroke: Option<String>,
    #[serde(default)]
    pub font_color: Option<String>,
    #[serde(default)]
    pub dashed: Option<bool>,
    #[serde(default)]
    pub rounded: Option<bool>,
    #[serde(default)]
    pub style: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateNodeSpec {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub shape: Option<DiagramShape>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub fill: Option<String>,
    #[serde(default)]
    pub stroke: Option<String>,
    #[serde(default)]
    pub font_color: Option<String>,
    #[serde(default)]
    pub dashed: Option<bool>,
    #[serde(default)]
    pub rounded: Option<bool>,
    #[serde(default)]
    pub style: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddEdgeSpec {
    #[serde(default)]
    pub id: Option<String>,
    pub source: String,
    pub target: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub routing: Option<EdgeRouting>,
    #[serde(default)]
    pub start_arrow: Option<String>,
    #[serde(default)]
    pub end_arrow: Option<String>,
    #[serde(default)]
    pub stroke: Option<String>,
    #[serde(default)]
    pub dashed: Option<bool>,
    #[serde(default)]
    pub waypoints: Option<Vec<[f64; 2]>>,
    #[serde(default)]
    pub style: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateEdgeSpec {
    pub id: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub routing: Option<EdgeRouting>,
    #[serde(default)]
    pub start_arrow: Option<String>,
    #[serde(default)]
    pub end_arrow: Option<String>,
    #[serde(default)]
    pub stroke: Option<String>,
    #[serde(default)]
    pub dashed: Option<bool>,
    #[serde(default)]
    pub waypoints: Option<Vec<[f64; 2]>>,
    #[serde(default)]
    pub style: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum DiagramOp {
    AddNodes {
        nodes: Vec<AddNodeSpec>,
    },
    UpdateNodes {
        nodes: Vec<UpdateNodeSpec>,
    },
    RemoveNodes {
        ids: Vec<String>,
        #[serde(default)]
        cascade_edges: Option<bool>,
    },
    AddEdges {
        edges: Vec<AddEdgeSpec>,
    },
    UpdateEdges {
        edges: Vec<UpdateEdgeSpec>,
    },
    RemoveEdges {
        ids: Vec<String>,
    },
    AddGroup {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        label: String,
        #[serde(default, alias = "shape")]
        kind: Option<GroupKind>,
        children: Vec<String>,
        #[serde(default)]
        padding: Option<f64>,
        #[serde(default)]
        fill: Option<String>,
        #[serde(default)]
        stroke: Option<String>,
        #[serde(default)]
        font_color: Option<String>,
        #[serde(default)]
        dashed: Option<bool>,
        #[serde(default)]
        style: Option<String>,
    },
    AutoLayout {
        #[serde(default)]
        direction: Option<LayoutDirection>,
        #[serde(default)]
        spacing_x: Option<f64>,
        #[serde(default)]
        spacing_y: Option<f64>,
        #[serde(default)]
        origin_x: Option<f64>,
        #[serde(default)]
        origin_y: Option<f64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagramWriteRequest {
    pub path: String,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub expected_etag: Option<String>,
    #[serde(default)]
    pub create_if_missing: Option<bool>,
    #[serde(default)]
    pub must_not_exist: bool,
    #[serde(default)]
    pub raw_xml: Option<String>,
    #[serde(default)]
    pub ops: Vec<DiagramOp>,
}

// ---------------------------------------------------------------------------
// Public Workspace API & Tool Metadata
// ---------------------------------------------------------------------------

/// Validates and normalizes a workspace-relative `.drawio` or `.drawio.xml` path.
pub fn validate_diagram_relative_path(path: &str) -> Result<String, E> {
    if path.is_empty() || path.len() > MAX_PATH_BYTES {
        return Err(E::InvalidInput);
    }
    if path.starts_with(['/', '\\']) || path == "~" || path.starts_with("~/") {
        return Err(E::Forbidden);
    }
    if path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && matches!(path.as_bytes().get(1), Some(b':'))
    {
        return Err(E::Forbidden);
    }
    let normalized_slash = path.replace('\\', "/");
    if normalized_slash.split('/').any(|part| part == "..") {
        return Err(E::Forbidden);
    }
    let normalized = normalized_relative(path).map_err(|_| E::InvalidInput)?;
    if !is_diagram_filename(&normalized) {
        return Err(E::InvalidInput);
    }
    if protected_path(&normalized) {
        return Err(E::Forbidden);
    }
    Ok(normalized)
}

/// Parses validated `.drawio` XML and returns the structured `DiagramModel` for
/// the requested page (or page 0 when `page` is `None`).
pub fn parse_diagram_model(raw_xml: &str, page: Option<&str>) -> Result<DiagramModel, E> {
    let doc = MxFileDoc::parse(raw_xml)?;
    let index = doc.find_page_index(page)?;
    let summaries = doc.page_summaries();
    Ok(doc.pages[index].to_model(summaries))
}

/// Walks the workspace safely and lists `.drawio` / `.drawio.xml` files.
pub fn list_workspace_diagrams(
    workspace: &Path,
    private_state: &Path,
    prefix: Option<&str>,
    limit: usize,
) -> Result<Value, E> {
    if limit == 0 || limit > MAX_LIST_LIMIT {
        return Err(E::InvalidInput);
    }
    let deadline = Instant::now() + Duration::from_millis(2_500);
    let clean_prefix = match prefix {
        Some(raw) if !raw.trim().is_empty() => Some(validate_list_prefix(raw)?),
        _ => None,
    };
    let (canon_workspace, canon_private) =
        canonical_workspace_and_private(workspace, private_state)?;
    let mut items = Vec::new();
    let mut examined = 0usize;
    let mut truncated = false;
    walk_diagrams(
        &canon_workspace,
        &canon_workspace,
        &canon_private,
        clean_prefix.as_deref(),
        deadline,
        0,
        limit,
        &mut examined,
        &mut truncated,
        &mut items,
    )?;
    let total = items.len();
    Ok(json!({
        "items": items,
        "total": total,
        "truncated": truncated,
    }))
}

/// Reads a `.drawio` / `.drawio.xml` diagram from the workspace.
pub fn read_workspace_diagram(
    workspace: &Path,
    private_state: &Path,
    path: &str,
    page: Option<&str>,
    include_xml: bool,
) -> Result<DiagramReadOutput, E> {
    let relative = validate_diagram_relative_path(path)?;
    let (canon_workspace, canon_private) =
        canonical_workspace_and_private(workspace, private_state)?;
    let target = ensure_existing_file_safe(&canon_workspace, &canon_private, &relative)?;
    let (bytes, modified_ms) = read_bounded_diagram_file(&target)?;
    let etag = sha256_hex(&bytes);
    let byte_length = bytes.len() as u64;
    let raw_xml = String::from_utf8(bytes).map_err(|_| E::InvalidInput)?;
    let doc = MxFileDoc::parse(&raw_xml)?;
    let index = doc.find_page_index(page)?;
    let summaries = doc.page_summaries();
    let model = doc.pages[index].to_model(summaries);
    Ok(DiagramReadOutput {
        path: relative,
        etag,
        modified_ms,
        byte_length,
        xml: include_xml.then_some(raw_xml),
        model,
    })
}

/// Validates and atomically writes raw `.drawio` XML into the workspace.
pub fn write_workspace_diagram_xml(
    workspace: &Path,
    private_state: &Path,
    path: &str,
    raw_xml: &str,
    expected_etag: Option<&str>,
    create_if_missing: bool,
) -> Result<DiagramWriteOutput, E> {
    write_workspace_diagram_xml_checked(
        workspace,
        private_state,
        path,
        raw_xml,
        expected_etag,
        create_if_missing,
        false,
    )
}

/// Validates and atomically writes raw `.drawio` XML into the workspace,
/// optionally refusing to overwrite an existing file (`must_not_exist`).
pub fn write_workspace_diagram_xml_checked(
    workspace: &Path,
    private_state: &Path,
    path: &str,
    raw_xml: &str,
    expected_etag: Option<&str>,
    create_if_missing: bool,
    must_not_exist: bool,
) -> Result<DiagramWriteOutput, E> {
    if must_not_exist && !create_if_missing {
        return Err(E::InvalidInput);
    }
    let relative = validate_diagram_relative_path(path)?;
    validate_raw_xml(raw_xml)?;
    let doc = MxFileDoc::parse(raw_xml)?;
    let (canon_workspace, canon_private) =
        canonical_workspace_and_private(workspace, private_state)?;
    let (target, existed) = ensure_target_writable(
        &canon_workspace,
        &canon_private,
        &relative,
        create_if_missing,
    )?;
    if must_not_exist && existed {
        return Err(E::WorkspaceTargetExists);
    }
    check_expected_etag(&target, existed, expected_etag)?;

    let out_bytes = raw_xml.as_bytes();
    if out_bytes.len() > MAX_DIAGRAM_BYTES {
        return Err(E::InvalidInput);
    }
    if must_not_exist {
        atomic_create_new_file(&target, out_bytes)?;
    } else {
        atomic_write_file(&target, out_bytes)?;
    }
    let modified_ms = file_modified_ms(&target);
    let etag = sha256_hex(out_bytes);
    let summaries = doc.page_summaries();
    let model = doc.pages[0].to_model(summaries);
    Ok(DiagramWriteOutput {
        path: relative,
        etag,
        modified_ms,
        byte_length: out_bytes.len() as u64,
        created: !existed,
        xml: raw_xml.to_owned(),
        model,
    })
}

/// Applies structured diagram operations (or validated `raw_xml`) and saves
/// clean, indented, uncompressed standard `.drawio` XML atomically.
pub fn apply_workspace_diagram_ops(
    workspace: &Path,
    private_state: &Path,
    request: DiagramWriteRequest,
) -> Result<DiagramWriteOutput, E> {
    let relative = validate_diagram_relative_path(&request.path)?;
    if request.ops.len() > MAX_OPS_PER_CALL {
        return Err(E::InvalidInput);
    }
    let create_if_missing = request.create_if_missing.unwrap_or(true);
    if request.must_not_exist && !create_if_missing {
        return Err(E::InvalidInput);
    }
    if let Some(raw_xml) = &request.raw_xml {
        if !request.ops.is_empty() {
            return Err(E::InvalidInput);
        }
        let mut output = write_workspace_diagram_xml_checked(
            workspace,
            private_state,
            &relative,
            raw_xml,
            request.expected_etag.as_deref(),
            create_if_missing,
            request.must_not_exist,
        )?;
        if request.page.is_some() {
            output.model = parse_diagram_model(&output.xml, request.page.as_deref())?;
        }
        return Ok(output);
    }

    let (canon_workspace, canon_private) =
        canonical_workspace_and_private(workspace, private_state)?;
    let (target, existed) = ensure_target_writable(
        &canon_workspace,
        &canon_private,
        &relative,
        create_if_missing,
    )?;
    if request.must_not_exist && existed {
        return Err(E::WorkspaceTargetExists);
    }
    check_expected_etag(&target, existed, request.expected_etag.as_deref())?;

    let mut doc = if existed {
        let (bytes, _) = read_bounded_diagram_file(&target)?;
        let text = String::from_utf8(bytes).map_err(|_| E::InvalidInput)?;
        MxFileDoc::parse(&text)?
    } else {
        MxFileDoc::empty(request.page.as_deref())
    };

    let page_index = if existed {
        doc.find_page_index(request.page.as_deref())?
    } else {
        0
    };

    {
        let page = &mut doc.pages[page_index];
        page.modified = true;
        for op in request.ops {
            page.apply_op(op)?;
            if page.nodes.len() + page.edges.len() > MAX_CELLS_PER_PAGE {
                return Err(E::InvalidInput);
            }
        }
    }

    let xml = doc.serialize_xml()?;
    if xml.len() > MAX_DIAGRAM_BYTES {
        return Err(E::InvalidInput);
    }
    validate_raw_xml(&xml)?;
    if request.must_not_exist {
        atomic_create_new_file(&target, xml.as_bytes())?;
    } else {
        atomic_write_file(&target, xml.as_bytes())?;
    }
    let modified_ms = file_modified_ms(&target);
    let etag = sha256_hex(xml.as_bytes());
    let summaries = doc.page_summaries();
    let model = doc.pages[page_index].to_model(summaries);
    Ok(DiagramWriteOutput {
        path: relative,
        etag,
        modified_ms,
        byte_length: xml.len() as u64,
        created: !existed,
        xml,
        model,
    })
}

/// Safely deletes an existing `.drawio` / `.drawio.xml` diagram from the workspace.
pub fn delete_workspace_diagram(
    workspace: &Path,
    private_state: &Path,
    path: &str,
    expected_etag: Option<&str>,
) -> Result<String, E> {
    let relative = validate_diagram_relative_path(path)?;
    let (canon_workspace, canon_private) =
        canonical_workspace_and_private(workspace, private_state)?;
    let target = ensure_existing_file_safe(&canon_workspace, &canon_private, &relative)?;
    check_expected_etag(&target, true, expected_etag)?;
    fs::remove_file(&target).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            E::NotFound
        } else if err.kind() == std::io::ErrorKind::PermissionDenied {
            E::WorkspaceNotWritable
        } else {
            E::Storage
        }
    })?;
    Ok(relative)
}

/// Atomically renames or moves an existing `.drawio` / `.drawio.xml` diagram
/// within the workspace without overwriting an existing target file.
pub fn rename_workspace_diagram(
    workspace: &Path,
    private_state: &Path,
    path: &str,
    new_path: &str,
    expected_etag: Option<&str>,
) -> Result<DiagramRenameOutput, E> {
    let old_relative = validate_diagram_relative_path(path)?;
    let new_relative = validate_diagram_relative_path(new_path)?;
    let (canon_workspace, canon_private) =
        canonical_workspace_and_private(workspace, private_state)?;
    let src = ensure_existing_file_safe(&canon_workspace, &canon_private, &old_relative)?;
    check_expected_etag(&src, true, expected_etag)?;

    if old_relative == new_relative {
        return Err(E::WorkspaceTargetExists);
    }
    let case_only_windows = cfg!(windows) && old_relative.eq_ignore_ascii_case(&new_relative);

    let (dst, existed) =
        ensure_target_writable(&canon_workspace, &canon_private, &new_relative, true)?;
    let final_dst = if existed {
        if case_only_windows {
            let file_name = new_relative.rsplit('/').next().ok_or(E::InvalidInput)?;
            dst.parent().ok_or(E::Storage)?.join(file_name)
        } else {
            return Err(E::WorkspaceTargetExists);
        }
    } else {
        dst
    };

    if case_only_windows {
        fs::rename(&src, &final_dst).map_err(|err| {
            if err.kind() == std::io::ErrorKind::PermissionDenied {
                E::WorkspaceNotWritable
            } else {
                E::Storage
            }
        })?;
    } else {
        match fs::hard_link(&src, &final_dst) {
            Ok(()) => {
                if let Err(err) = fs::remove_file(&src) {
                    let _ = fs::remove_file(&final_dst);
                    return Err(if err.kind() == std::io::ErrorKind::PermissionDenied {
                        E::WorkspaceNotWritable
                    } else {
                        E::Storage
                    });
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(E::WorkspaceTargetExists);
            }
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                return Err(E::WorkspaceNotWritable);
            }
            Err(_) => {
                match fs::symlink_metadata(&final_dst) {
                    Ok(_) => return Err(E::WorkspaceTargetExists),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err(E::Storage),
                }
                fs::rename(&src, &final_dst).map_err(|err| {
                    if err.kind() == std::io::ErrorKind::PermissionDenied {
                        E::WorkspaceNotWritable
                    } else {
                        E::Storage
                    }
                })?;
            }
        }
    }

    let (bytes, modified_ms) = read_bounded_diagram_file(&final_dst)?;
    let etag = sha256_hex(&bytes);
    Ok(DiagramRenameOutput {
        old_path: old_relative,
        path: new_relative,
        etag,
        modified_ms,
        byte_length: bytes.len() as u64,
    })
}

/// JSON schemas for `lab_diagram_list`, `lab_diagram_read`, and `lab_diagram_write`.
pub fn diagram_tool_descriptions() -> Vec<Value> {
    let string = json!({"type": "string"});
    let number = json!({"type": "number"});
    let shape_enum = json!({
        "enum": [
            "rectangle", "rounded", "ellipse", "diamond", "cylinder",
            "actor", "cloud", "container", "swimlane", "note"
        ]
    });
    let routing_enum = json!({
        "enum": ["orthogonal", "curved", "straight"]
    });
    let waypoints_schema = json!({
        "type": "array",
        "maxItems": 64,
        "items": {
            "type": "array",
            "minItems": 2,
            "maxItems": 2,
            "items": number
        }
    });
    let add_node_item = json!({
        "type": "object",
        "properties": {
            "id": string,
            "label": string,
            "shape": shape_enum,
            "x": number,
            "y": number,
            "width": number,
            "height": number,
            "parent": string,
            "fill": string,
            "stroke": string,
            "font_color": string,
            "dashed": {"type": "boolean"},
            "rounded": {"type": "boolean"},
            "style": string
        },
        "additionalProperties": false
    });
    let update_node_item = json!({
        "type": "object",
        "properties": {
            "id": string,
            "label": string,
            "shape": shape_enum,
            "x": number,
            "y": number,
            "width": number,
            "height": number,
            "parent": string,
            "fill": string,
            "stroke": string,
            "font_color": string,
            "dashed": {"type": "boolean"},
            "rounded": {"type": "boolean"},
            "style": string
        },
        "required": ["id"],
        "additionalProperties": false
    });
    let add_edge_item = json!({
        "type": "object",
        "properties": {
            "id": string,
            "source": string,
            "target": string,
            "label": string,
            "routing": routing_enum,
            "start_arrow": string,
            "end_arrow": string,
            "stroke": string,
            "dashed": {"type": "boolean"},
            "waypoints": waypoints_schema,
            "style": string
        },
        "required": ["source", "target"],
        "additionalProperties": false
    });
    let update_edge_item = json!({
        "type": "object",
        "properties": {
            "id": string,
            "source": string,
            "target": string,
            "label": string,
            "routing": routing_enum,
            "start_arrow": string,
            "end_arrow": string,
            "stroke": string,
            "dashed": {"type": "boolean"},
            "waypoints": waypoints_schema,
            "style": string
        },
        "required": ["id"],
        "additionalProperties": false
    });
    let op_schema = json!({
        "type": "object",
        "properties": {
            "op": {
                "enum": [
                    "add_nodes",
                    "update_nodes",
                    "remove_nodes",
                    "add_edges",
                    "update_edges",
                    "remove_edges",
                    "add_group",
                    "auto_layout"
                ]
            },
            "nodes": {
                "type": "array",
                "items": add_node_item
            },
            "ids": {
                "type": "array",
                "items": string
            },
            "cascade_edges": {"type": "boolean"},
            "edges": {
                "type": "array",
                "items": add_edge_item
            },
            "id": string,
            "label": string,
            "kind": {"enum": ["container", "swimlane"]},
            "children": {
                "type": "array",
                "items": string
            },
            "padding": number,
            "fill": string,
            "stroke": string,
            "font_color": string,
            "dashed": {"type": "boolean"},
            "style": string,
            "direction": {"enum": ["LR", "TB"]},
            "spacing_x": number,
            "spacing_y": number,
            "origin_x": number,
            "origin_y": number
        },
        "required": ["op"],
        "oneOf": [
            {
                "properties": {
                    "op": {"const": "add_nodes"},
                    "nodes": {"type": "array", "items": add_node_item}
                },
                "required": ["op", "nodes"]
            },
            {
                "properties": {
                    "op": {"const": "update_nodes"},
                    "nodes": {"type": "array", "items": update_node_item}
                },
                "required": ["op", "nodes"]
            },
            {
                "properties": {
                    "op": {"const": "remove_nodes"},
                    "ids": {"type": "array", "items": string},
                    "cascade_edges": {"type": "boolean"}
                },
                "required": ["op", "ids"]
            },
            {
                "properties": {
                    "op": {"const": "add_edges"},
                    "edges": {"type": "array", "items": add_edge_item}
                },
                "required": ["op", "edges"]
            },
            {
                "properties": {
                    "op": {"const": "update_edges"},
                    "edges": {"type": "array", "items": update_edge_item}
                },
                "required": ["op", "edges"]
            },
            {
                "properties": {
                    "op": {"const": "remove_edges"},
                    "ids": {"type": "array", "items": string}
                },
                "required": ["op", "ids"]
            },
            {
                "properties": {
                    "op": {"const": "add_group"},
                    "id": string,
                    "label": string,
                    "kind": {"enum": ["container", "swimlane"]},
                    "children": {"type": "array", "minItems": 1, "items": string},
                    "padding": number,
                    "fill": string,
                    "stroke": string,
                    "font_color": string,
                    "dashed": {"type": "boolean"},
                    "style": string
                },
                "required": ["op", "children"]
            },
            {
                "properties": {
                    "op": {"const": "auto_layout"},
                    "direction": {"enum": ["LR", "TB"]},
                    "spacing_x": number,
                    "spacing_y": number,
                    "origin_x": number,
                    "origin_y": number
                },
                "required": ["op"]
            }
        ]
    });

    vec![
        json!({
            "name": "lab_diagram_list",
            "description": "List workspace-relative .drawio / .drawio.xml diagram files with size, modified timestamp, ETag, and page summaries.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prefix": {
                        "type": "string",
                        "description": "Optional workspace-relative path prefix filter (e.g. 'diagrams/')."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_LIST_LIMIT,
                        "description": "Maximum number of diagram files to return (default 50)."
                    }
                },
                "required": [],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "lab_diagram_read",
            "description": "Read a workspace .drawio / .drawio.xml file and return its ETag and structured graph model (pages, nodes with absolute coordinates, edges, groups). Set include_xml=true only when raw mxGraph XML is needed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Workspace-relative path ending in .drawio or .drawio.xml."
                    },
                    "page": {
                        "type": "string",
                        "description": "Optional page ID or page name; defaults to the first page."
                    },
                    "include_xml": {
                        "type": "boolean",
                        "description": "Include raw XML string in the response (default false)."
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "lab_diagram_write",
            "description": "Create or edit a workspace .drawio / .drawio.xml file using structured ops (add_nodes, update_nodes, remove_nodes, add_edges, update_edges, remove_edges, add_group, auto_layout) or validated raw_xml. Pass expected_etag from lab_diagram_read for optimistic concurrency on existing files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Workspace-relative path ending in .drawio or .drawio.xml."
                    },
                    "page": {
                        "type": "string",
                        "description": "Optional target page ID or page name."
                    },
                    "expected_etag": {
                        "type": "string",
                        "description": "Expected SHA-256 ETag of the existing file to prevent overwriting concurrent edits."
                    },
                    "create_if_missing": {
                        "type": "boolean",
                        "description": "Create the file and workspace-internal parent folders if absent (default true)."
                    },
                    "raw_xml": {
                        "type": "string",
                        "description": "Complete standard <mxfile> XML. Mutually exclusive with ops."
                    },
                    "ops": {
                        "type": "array",
                        "maxItems": MAX_OPS_PER_CALL,
                        "items": op_schema,
                        "description": "Ordered structured graph mutations applied to the selected page."
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        }),
    ]
}

/// Concise, bounded summary for Fine-mode permission approvals.
pub fn diagram_permission_summary(kind: &str, payload: &Value) -> String {
    let bare = kind.strip_prefix("mcp__prismlab__").unwrap_or(kind);
    match bare {
        "lab_diagram_list" => {
            let mut summary = format!("列出工作区 Draw.io 图表（{kind}）");
            if let Some(prefix) = payload["prefix"].as_str()
                && !prefix.is_empty()
            {
                let _ = write!(summary, "\n前缀：{}", clip_summary(prefix, 200));
            }
            if let Some(limit) = payload["limit"].as_u64() {
                let _ = write!(summary, "\n数量上限：{limit}");
            }
            summary
        }
        "lab_diagram_read" => {
            let path = payload["path"].as_str().unwrap_or("<未提供路径>");
            let mut summary = format!(
                "读取工作区 Draw.io 图表（{kind}）\n路径：{}",
                clip_summary(path, 260)
            );
            if let Some(page) = payload["page"].as_str() {
                let _ = write!(summary, "\n页面：{}", clip_summary(page, 120));
            }
            if payload["include_xml"].as_bool() == Some(true) {
                summary.push_str("\n包含原始 XML：是");
            }
            summary
        }
        "lab_diagram_write" => {
            let path = payload["path"].as_str().unwrap_or("<未提供路径>");
            let mut summary = format!(
                "创建或修改工作区 Draw.io 图表（{kind}）\n路径：{}",
                clip_summary(path, 260)
            );
            if let Some(page) = payload["page"].as_str() {
                let _ = write!(summary, "\n页面：{}", clip_summary(page, 120));
            }
            if let Some(etag) = payload["expected_etag"].as_str() {
                let _ = write!(summary, "\n期望 ETag：{}", clip_summary(etag, 64));
            }
            if let Some(create) = payload["create_if_missing"].as_bool() {
                let _ = write!(
                    summary,
                    "\n不存在时创建：{}",
                    if create { "是" } else { "否" }
                );
            }
            if let Some(raw) = payload["raw_xml"].as_str() {
                let _ = write!(summary, "\n写入方式：原始 XML（{} 字节）", raw.len());
            } else if let Some(ops) = payload["ops"].as_array() {
                let labels = ops
                    .iter()
                    .take(12)
                    .map(|item| {
                        let op = item["op"].as_str().unwrap_or("unknown");
                        match op {
                            "add_nodes" | "update_nodes" => {
                                let n = item["nodes"].as_array().map_or(0, Vec::len);
                                format!("{op}({n})")
                            }
                            "remove_nodes" | "remove_edges" => {
                                let n = item["ids"].as_array().map_or(0, Vec::len);
                                format!("{op}({n})")
                            }
                            "add_edges" | "update_edges" => {
                                let n = item["edges"].as_array().map_or(0, Vec::len);
                                format!("{op}({n})")
                            }
                            "add_group" => {
                                let n = item["children"].as_array().map_or(0, Vec::len);
                                format!("{op}({n})")
                            }
                            "auto_layout" => {
                                let dir = item["direction"].as_str().unwrap_or("LR");
                                format!("{op}({dir})")
                            }
                            _ => op.to_owned(),
                        }
                    })
                    .collect::<Vec<_>>();
                let more = if ops.len() > 12 {
                    format!(" 等共 {} 步", ops.len())
                } else {
                    String::new()
                };
                let _ = write!(summary, "\n结构化操作：{}{more}", labels.join(", "));
            }
            summary
        }
        _ => format!("Draw.io 图表操作（{kind}）"),
    }
}

/// Argument whitelist for `activity.rs` redaction and display projection.
pub fn diagram_argument_fields(tool: &str) -> Option<&'static [&'static str]> {
    Some(match tool.strip_prefix("mcp__prismlab__").unwrap_or(tool) {
        "lab_diagram_list" => &["prefix", "limit"],
        "lab_diagram_read" => &["path", "page", "include_xml"],
        "lab_diagram_write" => &[
            "path",
            "page",
            "expected_etag",
            "create_if_missing",
            "ops",
            "raw_xml",
        ],
        _ => return None,
    })
}

fn clip_summary(text: &str, max_chars: usize) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect();
    if text.chars().count() > max_chars {
        format!("{cleaned}…")
    } else {
        cleaned
    }
}

// ---------------------------------------------------------------------------
// Path Safety, Workspace Walking & Atomic I/O
// ---------------------------------------------------------------------------

fn is_diagram_filename(path: &str) -> bool {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let lower = file_name.to_ascii_lowercase();
    if let Some(stem) = lower.strip_suffix(".drawio.xml") {
        !stem.is_empty()
    } else if let Some(stem) = lower.strip_suffix(".drawio") {
        !stem.is_empty()
    } else {
        false
    }
}

fn validate_list_prefix(prefix: &str) -> Result<String, E> {
    if prefix.len() > MAX_PATH_BYTES || prefix.chars().any(char::is_control) {
        return Err(E::InvalidInput);
    }
    if prefix.starts_with(['/', '\\']) || prefix == "~" || prefix.starts_with("~/") {
        return Err(E::Forbidden);
    }
    let normalized = prefix.replace('\\', "/");
    let trimmed = normalized.trim_start_matches("./");
    if trimmed.split('/').any(|part| part == "..") {
        return Err(E::Forbidden);
    }
    if trimmed.is_empty() {
        return Err(E::InvalidInput);
    }
    Ok(trimmed.to_owned())
}

fn canonical_workspace_and_private(
    workspace: &Path,
    private_state: &Path,
) -> Result<(PathBuf, PathBuf), E> {
    if !workspace.is_absolute()
        || workspace
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(E::InvalidInput);
    }
    let ws_meta = fs::metadata(workspace).map_err(|_| E::WorkspaceUnreadable)?;
    if !ws_meta.is_dir() {
        return Err(E::WorkspaceUnreadable);
    }
    let canon_ws = fs::canonicalize(workspace).map_err(|_| E::WorkspaceUnreadable)?;
    let canon_private = match fs::canonicalize(private_state) {
        Ok(p) => p,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => private_state.to_path_buf(),
        Err(_) => return Err(E::Storage),
    };
    Ok((canon_ws, canon_private))
}

fn path_within(path: &Path, root: &Path) -> bool {
    if cfg!(windows) {
        let p = normalized_os_path(path).to_lowercase();
        let r = normalized_os_path(root).to_lowercase();
        let r_trim = r.trim_end_matches('/');
        p == r_trim
            || p.strip_prefix(r_trim)
                .is_some_and(|rest| rest.starts_with('/'))
    } else {
        path.starts_with(root)
    }
}

fn normalized_os_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        if let Some(unc) = text.strip_prefix("//?/UNC/") {
            return format!("//{unc}");
        }
        if let Some(normal) = text.strip_prefix("//?/") {
            return normal.to_owned();
        }
    }
    text
}

fn ensure_existing_file_safe(
    canon_workspace: &Path,
    canon_private: &Path,
    relative: &str,
) -> Result<PathBuf, E> {
    let mut cur = canon_workspace.to_path_buf();
    for part in relative.split('/') {
        cur.push(part);
        let meta = fs::symlink_metadata(&cur).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                E::NotFound
            } else {
                E::Storage
            }
        })?;
        if linked(&meta) {
            return Err(E::Forbidden);
        }
    }
    let meta = fs::symlink_metadata(&cur).map_err(|_| E::NotFound)?;
    if !meta.is_file() || linked(&meta) {
        return Err(E::Forbidden);
    }
    let actual = fs::canonicalize(&cur).map_err(|_| E::Storage)?;
    if !path_within(&actual, canon_workspace)
        || path_within(&actual, canon_private)
        || protected_path(&normalized_os_path(&actual))
    {
        return Err(E::Forbidden);
    }
    Ok(actual)
}

fn ensure_target_writable(
    canon_workspace: &Path,
    canon_private: &Path,
    relative: &str,
    create_if_missing: bool,
) -> Result<(PathBuf, bool), E> {
    let parts: Vec<&str> = relative.split('/').collect();
    if parts.is_empty() {
        return Err(E::InvalidInput);
    }
    let (file_name, parent_parts) = parts.split_last().ok_or(E::InvalidInput)?;
    let mut dir = canon_workspace.to_path_buf();
    for &part in parent_parts {
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(meta) => {
                if linked(&meta) || !meta.is_dir() {
                    return Err(E::Forbidden);
                }
                let canon_dir = fs::canonicalize(&dir).map_err(|_| E::Storage)?;
                if !path_within(&canon_dir, canon_workspace)
                    || path_within(&canon_dir, canon_private)
                {
                    return Err(E::Forbidden);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if !create_if_missing {
                    return Err(E::NotFound);
                }
                fs::create_dir(&dir).map_err(|_| E::WorkspaceNotWritable)?;
                let meta = fs::symlink_metadata(&dir).map_err(|_| E::Storage)?;
                if linked(&meta) || !meta.is_dir() {
                    return Err(E::Forbidden);
                }
                let canon_dir = fs::canonicalize(&dir).map_err(|_| E::Storage)?;
                if !path_within(&canon_dir, canon_workspace)
                    || path_within(&canon_dir, canon_private)
                {
                    return Err(E::Forbidden);
                }
            }
            Err(_) => return Err(E::Storage),
        }
    }

    let target = dir.join(file_name);
    match fs::symlink_metadata(&target) {
        Ok(meta) => {
            if linked(&meta) || !meta.is_file() {
                return Err(E::Forbidden);
            }
            let actual = fs::canonicalize(&target).map_err(|_| E::Storage)?;
            if !path_within(&actual, canon_workspace)
                || path_within(&actual, canon_private)
                || protected_path(&normalized_os_path(&actual))
            {
                return Err(E::Forbidden);
            }
            Ok((actual, true))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if !create_if_missing {
                return Err(E::NotFound);
            }
            let canon_parent = fs::canonicalize(&dir).map_err(|_| E::Storage)?;
            if !path_within(&canon_parent, canon_workspace)
                || path_within(&canon_parent, canon_private)
            {
                return Err(E::Forbidden);
            }
            Ok((canon_parent.join(file_name), false))
        }
        Err(_) => Err(E::Storage),
    }
}

fn read_bounded_diagram_file(path: &Path) -> Result<(Vec<u8>, u64), E> {
    let mut file = fs::File::open(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            E::NotFound
        } else {
            E::Storage
        }
    })?;
    let meta = file.metadata().map_err(|_| E::Storage)?;
    if linked(&meta) || !meta.is_file() {
        return Err(E::Forbidden);
    }
    if meta.len() > MAX_DIAGRAM_BYTES as u64 {
        return Err(E::InvalidInput);
    }
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    let mut buf = Vec::with_capacity(meta.len() as usize);
    (&mut file)
        .take(MAX_DIAGRAM_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| E::Storage)?;
    if buf.len() > MAX_DIAGRAM_BYTES {
        return Err(E::InvalidInput);
    }
    Ok((buf, modified_ms))
}

fn file_modified_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn atomic_write_file(target: &Path, bytes: &[u8]) -> Result<(), E> {
    let parent = target.parent().ok_or(E::Storage)?;
    let tmp_name = crate::fresh_id(".drawio-tmp-")?;
    let tmp_path = parent.join(tmp_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|_| E::WorkspaceNotWritable)?;
    if file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .is_err()
    {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(E::Storage);
    }
    drop(file);
    if fs::rename(&tmp_path, target).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(E::Storage);
    }
    Ok(())
}

fn atomic_create_new_file(target: &Path, bytes: &[u8]) -> Result<(), E> {
    let parent = target.parent().ok_or(E::Storage)?;
    let tmp_name = crate::fresh_id(".drawio-tmp-")?;
    let tmp_path = parent.join(tmp_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|_| E::WorkspaceNotWritable)?;
    if file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .is_err()
    {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(E::Storage);
    }
    drop(file);
    match fs::hard_link(&tmp_path, target) {
        Ok(()) => {
            let _ = fs::remove_file(&tmp_path);
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&tmp_path);
            Err(E::WorkspaceTargetExists)
        }
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            let _ = fs::remove_file(&tmp_path);
            Err(E::WorkspaceNotWritable)
        }
        Err(_) => {
            match fs::symlink_metadata(target) {
                Ok(_) => {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(E::WorkspaceTargetExists);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(E::Storage);
                }
            }
            if fs::rename(&tmp_path, target).is_err() {
                let _ = fs::remove_file(&tmp_path);
                return Err(E::Storage);
            }
            Ok(())
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let hash = digest(&SHA256, bytes);
    let mut out = String::with_capacity(64);
    for byte in hash.as_ref() {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn etag_matches(actual: &str, expected: &str) -> bool {
    let clean = expected.trim();
    let clean = clean.strip_prefix("W/").unwrap_or(clean);
    let clean = clean
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(clean);
    actual.eq_ignore_ascii_case(clean)
}

fn check_expected_etag(target: &Path, existed: bool, expected_etag: Option<&str>) -> Result<(), E> {
    let Some(expected) = expected_etag.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if !existed {
        return Err(E::VersionConflict);
    }
    let (bytes, _) = read_bounded_diagram_file(target)?;
    let actual = sha256_hex(&bytes);
    if !etag_matches(&actual, expected) {
        return Err(E::VersionConflict);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn walk_diagrams(
    canon_workspace: &Path,
    dir: &Path,
    canon_private: &Path,
    prefix: Option<&str>,
    deadline: Instant,
    depth: usize,
    limit: usize,
    examined: &mut usize,
    truncated: &mut bool,
    out: &mut Vec<DiagramListEntry>,
) -> Result<(), E> {
    if Instant::now() >= deadline || depth > MAX_WALK_DEPTH {
        *truncated = true;
        return Ok(());
    }
    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => {
            *truncated = true;
            return Ok(());
        }
    };
    let mut entries = Vec::new();
    for entry in read_dir {
        if Instant::now() >= deadline {
            *truncated = true;
            break;
        }
        match entry {
            Ok(e) => entries.push(e),
            Err(_) => *truncated = true,
        }
    }
    if Instant::now() >= deadline {
        *truncated = true;
        return Ok(());
    }
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        if Instant::now() >= deadline {
            *truncated = true;
            return Ok(());
        }
        if *examined >= MAX_WALK_FILES {
            *truncated = true;
            return Ok(());
        }
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                *truncated = true;
                continue;
            }
        };
        if linked(&meta) {
            continue;
        }
        if path_within(&path, canon_private) {
            continue;
        }
        let Some(rel_path) = path
            .strip_prefix(canon_workspace)
            .ok()
            .and_then(Path::to_str)
            .map(|s| s.replace('\\', "/"))
        else {
            continue;
        };
        let file_name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if meta.is_dir() {
            if matches!(
                file_name_lower.as_str(),
                ".git"
                    | ".hg"
                    | ".svn"
                    | "node_modules"
                    | "target"
                    | "__pycache__"
                    | ".prismlab"
                    | "dist"
                    | "build"
                    | ".next"
                    | ".nuxt"
                    | ".venv"
                    | "venv"
                    | ".cache"
                    | ".turbo"
                    | ".pytest_cache"
                    | ".mypy_cache"
                    | ".tox"
                    | "coverage"
                    | "vendor"
                    | ".gradle"
                    | ".idea"
                    | ".vs"
                    | ".ccw"
                    | ".workflow"
            ) {
                continue;
            }
            if protected_path(&rel_path) {
                continue;
            }
            if let Some(pref) = prefix {
                let dir_prefix = format!("{rel_path}/");
                if !dir_prefix.starts_with(pref)
                    && !pref.starts_with(&dir_prefix)
                    && rel_path != pref
                {
                    continue;
                }
            }
            walk_diagrams(
                canon_workspace,
                &path,
                canon_private,
                prefix,
                deadline,
                depth + 1,
                limit,
                examined,
                truncated,
                out,
            )?;
            if Instant::now() >= deadline || (*truncated && out.len() >= limit) {
                return Ok(());
            }
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        *examined += 1;
        if !is_diagram_filename(&rel_path) || protected_path(&rel_path) {
            continue;
        }
        if let Some(pref) = prefix
            && !rel_path.starts_with(pref)
        {
            continue;
        }
        if out.len() >= limit {
            *truncated = true;
            return Ok(());
        }
        if Instant::now() >= deadline {
            *truncated = true;
            return Ok(());
        }
        if meta.len() > MAX_DIAGRAM_BYTES as u64 {
            continue;
        }
        let Ok((bytes, modified_ms)) = read_bounded_diagram_file(&path) else {
            continue;
        };
        if Instant::now() >= deadline {
            *truncated = true;
            return Ok(());
        }
        let etag = sha256_hex(&bytes);
        let byte_length = bytes.len() as u64;
        let pages = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| MxFileDoc::parse(text).ok())
            .map(|doc| doc.page_summaries())
            .unwrap_or_default();
        let page_count = pages.len();
        out.push(DiagramListEntry {
            path: rel_path,
            byte_length,
            modified_ms,
            etag,
            page_count,
            pages,
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// XML Security Validation
// ---------------------------------------------------------------------------

fn validate_raw_xml(raw: &str) -> Result<(), E> {
    if raw.is_empty() || raw.len() > MAX_DIAGRAM_BYTES || raw.contains('\0') {
        return Err(E::InvalidInput);
    }
    if contains_forbidden_xml_pattern(raw) {
        return Err(E::InvalidInput);
    }
    Ok(())
}

fn contains_forbidden_xml_pattern(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("<!doctype")
        || lower.contains("<!entity")
        || lower.contains("<script")
        || lower.contains("</script")
        || lower.contains("javascript:")
        || lower.contains("image=http")
        || lower.contains("image=https")
        || lower.contains("image=file:")
}

fn validate_style_safe(style: &str) -> Result<(), E> {
    if style.len() > 8192
        || style
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '\''))
        || contains_forbidden_xml_pattern(style)
    {
        return Err(E::InvalidInput);
    }
    Ok(())
}

fn validate_style_token_value(value: &str) -> Result<(), E> {
    if value.is_empty()
        || value.len() > 256
        || value
            .chars()
            .any(|c| c.is_control() || matches!(c, ';' | '=' | '<' | '>' | '"' | '\''))
        || contains_forbidden_xml_pattern(value)
    {
        return Err(E::InvalidInput);
    }
    Ok(())
}

fn validate_cell_id(id: &str) -> Result<(), E> {
    if id.is_empty()
        || id.len() > MAX_ID_BYTES
        || matches!(id, "0" | "1")
        || id.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '&' | '"' | '\'')
        })
    {
        return Err(E::InvalidInput);
    }
    Ok(())
}

fn validate_coord(val: f64) -> Result<f64, E> {
    if !val.is_finite() || val.abs() > MAX_COORD {
        return Err(E::InvalidInput);
    }
    Ok(val)
}

fn validate_dimension(val: f64) -> Result<f64, E> {
    if !val.is_finite() || val <= 0.0 || val > MAX_DIMENSION {
        return Err(E::InvalidInput);
    }
    Ok(val)
}

// ---------------------------------------------------------------------------
// Compressed Desktop Draw.io Payload Decoder (Pure Safe Rust)
// base64 -> RFC 1951 raw DEFLATE inflate (8 MiB cap) -> percent-decode
// ---------------------------------------------------------------------------

fn decode_compressed_diagram(payload: &str) -> Result<String, E> {
    let raw_deflate = base64_decode(payload)?;
    let inflated = match inflate_raw(&raw_deflate, MAX_DECOMPRESSED_BYTES) {
        Ok(bytes) => bytes,
        Err(_) if looks_like_zlib(&raw_deflate) => {
            inflate_raw(&raw_deflate[2..], MAX_DECOMPRESSED_BYTES)?
        }
        Err(err) => return Err(err),
    };
    let text = String::from_utf8(inflated).map_err(|_| E::InvalidInput)?;
    let trimmed = text.trim();
    if trimmed.starts_with('<') {
        return Ok(text);
    }
    let decoded_bytes = percent_decode_str(trimmed)?;
    if decoded_bytes.len() > MAX_DECOMPRESSED_BYTES {
        return Err(E::InvalidInput);
    }
    String::from_utf8(decoded_bytes).map_err(|_| E::InvalidInput)
}

fn looks_like_zlib(data: &[u8]) -> bool {
    if data.len() < 6 {
        return false;
    }
    let cmf = data[0];
    let flg = data[1];
    (cmf & 0x0f) == 8 && (cmf >> 4) <= 7 && ((u16::from(cmf) * 256 + u16::from(flg)) % 31 == 0)
}

fn base64_decode(input: &str) -> Result<Vec<u8>, E> {
    let mut vals = Vec::with_capacity(input.len());
    let mut seen_pad = false;
    for byte in input.bytes() {
        if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
            continue;
        }
        if byte == b'=' {
            seen_pad = true;
            continue;
        }
        if seen_pad {
            return Err(E::InvalidInput);
        }
        let v = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err(E::InvalidInput),
        };
        vals.push(v);
    }
    if vals.len() % 4 == 1 {
        return Err(E::InvalidInput);
    }
    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let mut chunks = vals.chunks_exact(4);
    for chunk in &mut chunks {
        let n = (u32::from(chunk[0]) << 18)
            | (u32::from(chunk[1]) << 12)
            | (u32::from(chunk[2]) << 6)
            | u32::from(chunk[3]);
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
    }
    let rem = chunks.remainder();
    match rem.len() {
        0 => {}
        2 => {
            let n = (u32::from(rem[0]) << 18) | (u32::from(rem[1]) << 12);
            out.push(((n >> 16) & 0xff) as u8);
        }
        3 => {
            let n =
                (u32::from(rem[0]) << 18) | (u32::from(rem[1]) << 12) | (u32::from(rem[2]) << 6);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        _ => return Err(E::InvalidInput),
    }
    Ok(out)
}

fn percent_decode_str(input: &str) -> Result<Vec<u8>, E> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(E::InvalidInput);
            }
            let hi = hex_nibble(bytes[i + 1]).ok_or(E::InvalidInput)?;
            let lo = hex_nibble(bytes[i + 2]).ok_or(E::InvalidInput)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u64,
    bit_count: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    fn ensure_bits(&mut self, n: u8) {
        while self.bit_count < n && self.pos < self.data.len() {
            self.bit_buf |= u64::from(self.data[self.pos]) << self.bit_count;
            self.bit_count += 8;
            self.pos += 1;
        }
    }

    fn read_bits(&mut self, n: u8) -> Option<u32> {
        if n == 0 {
            return Some(0);
        }
        self.ensure_bits(n);
        if self.bit_count < n {
            return None;
        }
        let mask = (1u64 << n) - 1;
        let val = (self.bit_buf & mask) as u32;
        self.bit_buf >>= n;
        self.bit_count -= n;
        Some(val)
    }

    fn align_to_byte(&mut self) {
        let rem = self.bit_count % 8;
        if rem > 0 {
            self.bit_buf >>= rem;
            self.bit_count -= rem;
        }
    }

    fn read_aligned_u16(&mut self) -> Option<u16> {
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Some(lo | (hi << 8))
    }

    fn read_aligned_bytes(
        &mut self,
        len: usize,
        out: &mut Vec<u8>,
        max_out: usize,
    ) -> Result<(), E> {
        if out.len().saturating_add(len) > max_out {
            return Err(E::InvalidInput);
        }
        let mut remaining = len;
        while remaining > 0 && self.bit_count >= 8 {
            let b = (self.bit_buf & 0xff) as u8;
            self.bit_buf >>= 8;
            self.bit_count -= 8;
            out.push(b);
            remaining -= 1;
        }
        if remaining > 0 {
            if self.pos.saturating_add(remaining) > self.data.len() {
                return Err(E::InvalidInput);
            }
            out.extend_from_slice(&self.data[self.pos..self.pos + remaining]);
            self.pos += remaining;
        }
        Ok(())
    }
}

const HUFFMAN_MAX_BITS: usize = 15;

struct HuffmanTable {
    counts: [u16; HUFFMAN_MAX_BITS + 1],
    symbols: Vec<u16>,
}

impl HuffmanTable {
    fn from_lengths(lengths: &[u8]) -> Result<Self, E> {
        let mut counts = [0u16; HUFFMAN_MAX_BITS + 1];
        for &len in lengths {
            let len = usize::from(len);
            if len > HUFFMAN_MAX_BITS {
                return Err(E::InvalidInput);
            }
            if len > 0 {
                counts[len] = counts[len].checked_add(1).ok_or(E::InvalidInput)?;
            }
        }
        let mut left: i32 = 1;
        for &count in &counts[1..=HUFFMAN_MAX_BITS] {
            left <<= 1;
            left -= i32::from(count);
            if left < 0 {
                return Err(E::InvalidInput);
            }
        }
        let mut offsets = [0usize; HUFFMAN_MAX_BITS + 1];
        let mut total = 0usize;
        for bits in 1..=HUFFMAN_MAX_BITS {
            offsets[bits] = total;
            total += usize::from(counts[bits]);
        }
        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[usize::from(len)];
                symbols[idx] = sym as u16;
                offsets[usize::from(len)] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, E> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: usize = 0;
        for len in 1..=HUFFMAN_MAX_BITS {
            let bit = reader.read_bits(1).ok_or(E::InvalidInput)? as i32;
            code |= bit;
            let count = i32::from(self.counts[len]);
            if code - count < first {
                let sym_idx = index + (code - first) as usize;
                return self.symbols.get(sym_idx).copied().ok_or(E::InvalidInput);
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(E::InvalidInput)
    }
}

fn inflate_raw(data: &[u8], max_out: usize) -> Result<Vec<u8>, E> {
    const LEN_BASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CODE_LEN_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    let mut reader = BitReader::new(data);
    let mut out = Vec::new();
    let mut fixed_tables: Option<(HuffmanTable, HuffmanTable)> = None;

    loop {
        let bfinal = reader.read_bits(1).ok_or(E::InvalidInput)?;
        let btype = reader.read_bits(2).ok_or(E::InvalidInput)?;
        match btype {
            0 => {
                reader.align_to_byte();
                let len = reader.read_aligned_u16().ok_or(E::InvalidInput)?;
                let nlen = reader.read_aligned_u16().ok_or(E::InvalidInput)?;
                if len != !nlen {
                    return Err(E::InvalidInput);
                }
                reader.read_aligned_bytes(usize::from(len), &mut out, max_out)?;
            }
            1 | 2 => {
                let dynamic_tables;
                let (lit_table, dist_table) = if btype == 1 {
                    let tables = fixed_tables.get_or_insert_with(|| {
                        let mut lit = [0u8; 288];
                        lit[..144].fill(8);
                        lit[144..256].fill(9);
                        lit[256..280].fill(7);
                        lit[280..288].fill(8);
                        let dist = [5u8; 32];
                        (
                            HuffmanTable::from_lengths(&lit).expect("fixed lit table"),
                            HuffmanTable::from_lengths(&dist).expect("fixed dist table"),
                        )
                    });
                    (&tables.0, &tables.1)
                } else {
                    let hlit = reader.read_bits(5).ok_or(E::InvalidInput)? as usize + 257;
                    let hdist = reader.read_bits(5).ok_or(E::InvalidInput)? as usize + 1;
                    let hclen = reader.read_bits(4).ok_or(E::InvalidInput)? as usize + 4;
                    if hlit > 286 || hdist > 30 {
                        return Err(E::InvalidInput);
                    }
                    let mut cl_lengths = [0u8; 19];
                    for &idx in &CODE_LEN_ORDER[..hclen] {
                        cl_lengths[idx] = reader.read_bits(3).ok_or(E::InvalidInput)? as u8;
                    }
                    let cl_table = HuffmanTable::from_lengths(&cl_lengths)?;
                    let total = hlit + hdist;
                    let mut lengths = Vec::with_capacity(total);
                    while lengths.len() < total {
                        let sym = cl_table.decode(&mut reader)?;
                        match sym {
                            0..=15 => lengths.push(sym as u8),
                            16 => {
                                let prev = *lengths.last().ok_or(E::InvalidInput)?;
                                let repeat =
                                    reader.read_bits(2).ok_or(E::InvalidInput)? as usize + 3;
                                if lengths.len() + repeat > total {
                                    return Err(E::InvalidInput);
                                }
                                lengths.resize(lengths.len() + repeat, prev);
                            }
                            17 => {
                                let repeat =
                                    reader.read_bits(3).ok_or(E::InvalidInput)? as usize + 3;
                                if lengths.len() + repeat > total {
                                    return Err(E::InvalidInput);
                                }
                                lengths.resize(lengths.len() + repeat, 0);
                            }
                            18 => {
                                let repeat =
                                    reader.read_bits(7).ok_or(E::InvalidInput)? as usize + 11;
                                if lengths.len() + repeat > total {
                                    return Err(E::InvalidInput);
                                }
                                lengths.resize(lengths.len() + repeat, 0);
                            }
                            _ => return Err(E::InvalidInput),
                        }
                    }
                    let lit = HuffmanTable::from_lengths(&lengths[..hlit])?;
                    let dist = HuffmanTable::from_lengths(&lengths[hlit..])?;
                    dynamic_tables = (lit, dist);
                    (&dynamic_tables.0, &dynamic_tables.1)
                };

                loop {
                    let sym = lit_table.decode(&mut reader)?;
                    if sym < 256 {
                        if out.len() >= max_out {
                            return Err(E::InvalidInput);
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let len_idx = usize::from(sym.checked_sub(257).ok_or(E::InvalidInput)?);
                        if len_idx >= LEN_BASE.len() {
                            return Err(E::InvalidInput);
                        }
                        let extra_len = reader
                            .read_bits(LEN_EXTRA[len_idx])
                            .ok_or(E::InvalidInput)?
                            as usize;
                        let length = LEN_BASE[len_idx] + extra_len;

                        let dist_sym = usize::from(dist_table.decode(&mut reader)?);
                        if dist_sym >= DIST_BASE.len() {
                            return Err(E::InvalidInput);
                        }
                        let extra_dist = reader
                            .read_bits(DIST_EXTRA[dist_sym])
                            .ok_or(E::InvalidInput)?
                            as usize;
                        let distance = DIST_BASE[dist_sym] + extra_dist;
                        if distance == 0
                            || distance > out.len()
                            || out.len().saturating_add(length) > max_out
                        {
                            return Err(E::InvalidInput);
                        }
                        for _ in 0..length {
                            let b = out[out.len() - distance];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return Err(E::InvalidInput),
        }
        if bfinal == 1 {
            break;
        }
    }

    Ok(out)
}

// ---------------------------------------------------------------------------
// Minimal Safe XML DOM Parser & Indented Serializer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct XmlElement {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<XmlNode>,
}

#[derive(Debug, Clone)]
enum XmlNode {
    Element(XmlElement),
    Text(String),
}

impl XmlElement {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn child_elements(&self) -> impl Iterator<Item = &XmlElement> {
        self.children.iter().filter_map(|node| match node {
            XmlNode::Element(el) => Some(el),
            XmlNode::Text(_) => None,
        })
    }

    fn text_content(&self) -> String {
        let mut out = String::new();
        for node in &self.children {
            if let XmlNode::Text(text) = node {
                out.push_str(text);
            }
        }
        out
    }

    fn validate_tree_safe(&self) -> Result<(), E> {
        let lower_name = self.name.to_ascii_lowercase();
        if lower_name == "script" {
            return Err(E::InvalidInput);
        }
        for (_, val) in &self.attrs {
            if contains_forbidden_xml_pattern(val) {
                return Err(E::InvalidInput);
            }
        }
        for child in &self.children {
            match child {
                XmlNode::Element(el) => el.validate_tree_safe()?,
                XmlNode::Text(text) => {
                    if contains_forbidden_xml_pattern(text) {
                        return Err(E::InvalidInput);
                    }
                }
            }
        }
        Ok(())
    }
}

struct XmlParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> XmlParser<'a> {
    fn new(src: &'a str) -> Self {
        let stripped = src.strip_prefix('\u{feff}').unwrap_or(src);
        Self {
            src: stripped,
            pos: 0,
        }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn skip_misc(&mut self) -> Result<(), E> {
        loop {
            self.skip_ws();
            let rest = self.rest();
            if rest.starts_with("<?") {
                let end = rest.find("?>").ok_or(E::InvalidInput)?;
                self.pos += end + 2;
            } else if rest.starts_with("<!--") {
                let end = rest.find("-->").ok_or(E::InvalidInput)?;
                self.pos += end + 3;
            } else if rest.starts_with("<!") {
                return Err(E::InvalidInput);
            } else {
                break;
            }
        }
        Ok(())
    }

    fn parse_document(&mut self) -> Result<XmlElement, E> {
        self.skip_misc()?;
        let root = self.parse_element(0)?;
        self.skip_misc()?;
        if !self.rest().is_empty() {
            return Err(E::InvalidInput);
        }
        root.validate_tree_safe()?;
        Ok(root)
    }

    fn parse_name(&mut self) -> Result<String, E> {
        let rest = self.rest();
        let mut end = 0;
        for (idx, ch) in rest.char_indices() {
            let valid = if idx == 0 {
                ch.is_ascii_alphabetic() || ch == '_' || ch == ':'
            } else {
                ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':')
            };
            if valid {
                end = idx + ch.len_utf8();
            } else {
                break;
            }
        }
        if end == 0 {
            return Err(E::InvalidInput);
        }
        let name = rest[..end].to_owned();
        self.pos += end;
        Ok(name)
    }

    fn parse_element(&mut self, depth: usize) -> Result<XmlElement, E> {
        if depth > MAX_XML_DEPTH {
            return Err(E::InvalidInput);
        }
        if !self.rest().starts_with('<') {
            return Err(E::InvalidInput);
        }
        self.pos += 1;
        let name = self.parse_name()?;
        let mut attrs = Vec::new();
        loop {
            self.skip_ws();
            let rest = self.rest();
            if rest.starts_with("/>") {
                self.pos += 2;
                return Ok(XmlElement {
                    name,
                    attrs,
                    children: Vec::new(),
                });
            }
            if rest.starts_with('>') {
                self.pos += 1;
                break;
            }
            let attr_name = self.parse_name()?;
            self.skip_ws();
            if !self.rest().starts_with('=') {
                return Err(E::InvalidInput);
            }
            self.pos += 1;
            self.skip_ws();
            let quote = self
                .rest()
                .as_bytes()
                .first()
                .copied()
                .ok_or(E::InvalidInput)?;
            if !matches!(quote, b'"' | b'\'') {
                return Err(E::InvalidInput);
            }
            self.pos += 1;
            let quote_char = quote as char;
            let end_idx = self.rest().find(quote_char).ok_or(E::InvalidInput)?;
            let raw_val = &self.rest()[..end_idx];
            let unescaped = unescape_xml(raw_val)?;
            self.pos += end_idx + 1;
            attrs.push((attr_name, unescaped));
        }

        let mut children = Vec::new();
        loop {
            let rest = self.rest();
            if rest.is_empty() {
                return Err(E::InvalidInput);
            }
            if rest.starts_with("</") {
                self.pos += 2;
                let close_name = self.parse_name()?;
                self.skip_ws();
                if close_name != name || !self.rest().starts_with('>') {
                    return Err(E::InvalidInput);
                }
                self.pos += 1;
                break;
            }
            if rest.starts_with("<!--") {
                let end = rest.find("-->").ok_or(E::InvalidInput)?;
                self.pos += end + 3;
                continue;
            }
            if rest.starts_with("<![CDATA[") {
                let end = rest.find("]]>").ok_or(E::InvalidInput)?;
                let text = rest[9..end].to_owned();
                self.pos += end + 3;
                children.push(XmlNode::Text(text));
                continue;
            }
            if rest.starts_with("<?") {
                let end = rest.find("?>").ok_or(E::InvalidInput)?;
                self.pos += end + 2;
                continue;
            }
            if rest.starts_with("<!") {
                return Err(E::InvalidInput);
            }
            if rest.starts_with('<') {
                children.push(XmlNode::Element(self.parse_element(depth + 1)?));
            } else {
                let next_lt = rest.find('<').ok_or(E::InvalidInput)?;
                let raw_text = &rest[..next_lt];
                self.pos += next_lt;
                let decoded = unescape_xml(raw_text)?;
                children.push(XmlNode::Text(decoded));
            }
        }

        Ok(XmlElement {
            name,
            attrs,
            children,
        })
    }
}

fn unescape_xml(input: &str) -> Result<String, E> {
    if !input.contains('&') {
        return Ok(input.to_owned());
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let code = u32::from_str_radix(&entity[2..], 16).map_err(|_| E::InvalidInput)?;
                if code == 0 {
                    return Err(E::InvalidInput);
                }
                let ch = char::from_u32(code).ok_or(E::InvalidInput)?;
                out.push(ch);
            }
            _ if entity.starts_with('#') => {
                let code = entity[1..].parse::<u32>().map_err(|_| E::InvalidInput)?;
                if code == 0 {
                    return Err(E::InvalidInput);
                }
                let ch = char::from_u32(code).ok_or(E::InvalidInput)?;
                out.push(ch);
            }
            _ => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn escape_xml_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#xa;"),
            '\r' => {}
            _ => out.push(ch),
        }
    }
    out
}

fn escape_xml_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn serialize_xml_element(el: &XmlElement, indent: usize, out: &mut String) {
    for _ in 0..indent {
        out.push_str("  ");
    }
    out.push('<');
    out.push_str(&el.name);
    for (key, val) in &el.attrs {
        out.push(' ');
        out.push_str(key);
        out.push_str("=\"");
        out.push_str(&escape_xml_attr(val));
        out.push('"');
    }
    let meaningful_children: Vec<&XmlNode> = el
        .children
        .iter()
        .filter(|node| match node {
            XmlNode::Element(_) => true,
            XmlNode::Text(t) => !t.trim().is_empty(),
        })
        .collect();
    if meaningful_children.is_empty() {
        out.push_str(" />\n");
        return;
    }
    if meaningful_children.len() == 1
        && let XmlNode::Text(text) = meaningful_children[0]
    {
        out.push('>');
        out.push_str(&escape_xml_text(text));
        out.push_str("</");
        out.push_str(&el.name);
        out.push_str(">\n");
        return;
    }
    out.push_str(">\n");
    for child in meaningful_children {
        match child {
            XmlNode::Element(child_el) => serialize_xml_element(child_el, indent + 1, out),
            XmlNode::Text(text) => {
                for _ in 0..=indent {
                    out.push_str("  ");
                }
                out.push_str(&escape_xml_text(text.trim()));
                out.push('\n');
            }
        }
    }
    for _ in 0..indent {
        out.push_str("  ");
    }
    out.push_str("</");
    out.push_str(&el.name);
    out.push_str(">\n");
}

// ---------------------------------------------------------------------------
// Label HTML <-> Plain Text Helpers
// ---------------------------------------------------------------------------

fn decode_cell_label(raw_value: &str, is_html: bool) -> String {
    if !is_html {
        return raw_value.replace("\r\n", "\n").replace('\r', "\n");
    }
    // Convert simple HTML line-break markup used by draw.io (`<br>`, `<div>`)
    // into clean `\n` while unescaping basic HTML entities.
    let mut text = raw_value.replace("\r\n", "\n").replace('\r', "\n");
    text = replace_case_insensitive(&text, "<br />", "\n");
    text = replace_case_insensitive(&text, "<br/>", "\n");
    text = replace_case_insensitive(&text, "<br>", "\n");
    text = replace_case_insensitive(&text, "</div><div>", "\n");
    text = replace_case_insensitive(&text, "</p><p>", "\n");
    text = replace_case_insensitive(&text, "</div>", "\n");
    text = replace_case_insensitive(&text, "</p>", "\n");
    text = strip_opening_block_tags(&text);
    while text.ends_with('\n')
        && !raw_value.ends_with('\n')
        && !raw_value.to_ascii_lowercase().ends_with("<br>")
        && !raw_value.to_ascii_lowercase().ends_with("<br/>")
    {
        text.pop();
    }
    decode_html_entities(&text)
}

fn encode_cell_label(label: &str, is_html: bool) -> String {
    if !is_html {
        return label.to_owned();
    }
    let normalized = label.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            out.push_str("<br>");
        }
        for ch in line.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                _ => out.push(ch),
            }
        }
    }
    out
}

fn replace_case_insensitive(haystack: &str, needle_lower: &str, replacement: &str) -> String {
    let lower = haystack.to_ascii_lowercase();
    if !lower.contains(needle_lower) {
        return haystack.to_owned();
    }
    let mut out = String::with_capacity(haystack.len());
    let mut start = 0;
    while let Some(offset) = lower[start..].find(needle_lower) {
        let abs = start + offset;
        out.push_str(&haystack[start..abs]);
        out.push_str(replacement);
        start = abs + needle_lower.len();
    }
    out.push_str(&haystack[start..]);
    out
}

fn strip_opening_block_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let after = &rest[lt..];
        let lower = after.to_ascii_lowercase();
        let is_block = lower.starts_with("<div")
            && after
                .as_bytes()
                .get(4)
                .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t'))
            || lower.starts_with("<p")
                && after
                    .as_bytes()
                    .get(2)
                    .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t'));
        if is_block && let Some(gt) = after.find('>') {
            rest = &after[gt + 1..];
            continue;
        }
        out.push('<');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        match entity {
            "nbsp" => out.push(' '),
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" | "#39" => out.push('\''),
            _ => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// Style KV Codec (Bidirectional Shapes, Routing & Lossless Preservation)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct StyleEntries {
    tokens: Vec<(String, Option<String>)>,
}

impl StyleEntries {
    fn parse(style: &str) -> Self {
        let mut tokens = Vec::new();
        for part in style.split(';') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                if !key.is_empty() {
                    tokens.push((key.to_owned(), Some(v.trim().to_owned())));
                }
            } else {
                tokens.push((trimmed.to_owned(), None));
            }
        }
        Self { tokens }
    }

    fn has_bare(&self, name: &str) -> bool {
        self.tokens
            .iter()
            .any(|(k, v)| v.is_none() && k.eq_ignore_ascii_case(name))
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.tokens
            .iter()
            .rev()
            .find(|(k, v)| v.is_some() && k.eq_ignore_ascii_case(key))
            .and_then(|(_, v)| v.as_deref())
    }

    fn is_html(&self) -> bool {
        self.get("html") == Some("1")
    }

    fn to_string_no_trailing(&self) -> Option<String> {
        if self.tokens.is_empty() {
            return None;
        }
        let mut out = String::new();
        for (idx, (k, v)) in self.tokens.iter().enumerate() {
            if idx > 0 {
                out.push(';');
            }
            out.push_str(k);
            if let Some(val) = v {
                out.push('=');
                out.push_str(val);
            }
        }
        Some(out)
    }
}

fn parse_node_style(
    raw_style: &str,
) -> (
    DiagramShape,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    Option<bool>,
    Option<String>,
    bool,
) {
    let entries = StyleEntries::parse(raw_style);
    let is_html = entries.is_html();
    let shape_val = entries.get("shape").map(str::to_ascii_lowercase);
    let rounded_val = entries.get("rounded").map(|v| v == "1");
    let container_val = entries.get("container") == Some("1");

    let shape = if entries.has_bare("swimlane") || shape_val.as_deref() == Some("swimlane") {
        DiagramShape::Swimlane
    } else if entries.has_bare("cloud") || shape_val.as_deref() == Some("cloud") {
        DiagramShape::Cloud
    } else if entries.has_bare("cylinder")
        || matches!(shape_val.as_deref(), Some("cylinder" | "cylinder3"))
    {
        DiagramShape::Cylinder
    } else if entries.has_bare("actor")
        || matches!(shape_val.as_deref(), Some("umlactor" | "actor"))
    {
        DiagramShape::Actor
    } else if entries.has_bare("note") || shape_val.as_deref() == Some("note") {
        DiagramShape::Note
    } else if entries.has_bare("rhombus")
        || matches!(shape_val.as_deref(), Some("rhombus" | "diamond"))
    {
        DiagramShape::Diamond
    } else if entries.has_bare("ellipse")
        || matches!(shape_val.as_deref(), Some("ellipse" | "doubleellipse"))
    {
        DiagramShape::Ellipse
    } else if container_val || entries.has_bare("group") {
        DiagramShape::Container
    } else if rounded_val == Some(true) {
        DiagramShape::Rounded
    } else {
        DiagramShape::Rectangle
    };

    let fill = entries.get("fillColor").map(str::to_owned);
    let stroke = entries.get("strokeColor").map(str::to_owned);
    let font_color = entries.get("fontColor").map(str::to_owned);
    let dashed = entries.get("dashed") == Some("1");

    let extra_tokens: Vec<(String, Option<String>)> = entries
        .tokens
        .into_iter()
        .filter(|(k, v)| !is_managed_node_style_token(k, v.as_deref(), shape))
        .collect();
    let extra = StyleEntries {
        tokens: extra_tokens,
    }
    .to_string_no_trailing();

    (
        shape,
        fill,
        stroke,
        font_color,
        dashed,
        rounded_val,
        extra,
        is_html,
    )
}

fn is_managed_node_style_token(key: &str, value: Option<&str>, shape: DiagramShape) -> bool {
    let lower = key.to_ascii_lowercase();
    if value.is_none() {
        return matches!(
            lower.as_str(),
            "ellipse" | "rhombus" | "swimlane" | "group" | "cylinder" | "actor" | "cloud" | "note"
        );
    }
    if matches!(
        lower.as_str(),
        "fillcolor" | "strokecolor" | "fontcolor" | "dashed" | "rounded" | "shape" | "container"
    ) {
        return true;
    }
    if lower == "whitespace" && value == Some("wrap") {
        return true;
    }
    if lower == "html" && value == Some("1") {
        return true;
    }
    if shape == DiagramShape::Swimlane && lower == "startsize" && value == Some("32") {
        return true;
    }
    false
}

fn build_node_style(node: &DiagramNode) -> (String, bool) {
    let extra = node
        .style
        .as_deref()
        .map(StyleEntries::parse)
        .unwrap_or_default();
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    let push_if_absent = |list: &mut Vec<(String, Option<String>)>, k: &str, v: Option<&str>| {
        let already_in_extra = extra
            .tokens
            .iter()
            .any(|(ek, ev)| ek.eq_ignore_ascii_case(k) && ev.is_some() == v.is_some());
        if !already_in_extra {
            list.push((k.to_owned(), v.map(str::to_owned)));
        }
    };

    match node.shape {
        DiagramShape::Rectangle => {
            let rounded = if node.rounded == Some(true) { "1" } else { "0" };
            out.push(("rounded".into(), Some(rounded.into())));
            push_if_absent(&mut out, "whiteSpace", Some("wrap"));
            push_if_absent(&mut out, "html", Some("1"));
        }
        DiagramShape::Rounded => {
            let rounded = if node.rounded == Some(false) {
                "0"
            } else {
                "1"
            };
            out.push(("rounded".into(), Some(rounded.into())));
            push_if_absent(&mut out, "whiteSpace", Some("wrap"));
            push_if_absent(&mut out, "html", Some("1"));
        }
        DiagramShape::Ellipse => {
            out.push(("ellipse".into(), None));
            push_if_absent(&mut out, "whiteSpace", Some("wrap"));
            push_if_absent(&mut out, "html", Some("1"));
        }
        DiagramShape::Diamond => {
            out.push(("rhombus".into(), None));
            push_if_absent(&mut out, "whiteSpace", Some("wrap"));
            push_if_absent(&mut out, "html", Some("1"));
        }
        DiagramShape::Cylinder => {
            out.push(("shape".into(), Some("cylinder3".into())));
            push_if_absent(&mut out, "whiteSpace", Some("wrap"));
            push_if_absent(&mut out, "html", Some("1"));
            push_if_absent(&mut out, "boundedLbl", Some("1"));
            push_if_absent(&mut out, "backgroundOutline", Some("1"));
            push_if_absent(&mut out, "size", Some("15"));
        }
        DiagramShape::Actor => {
            out.push(("shape".into(), Some("umlActor".into())));
            push_if_absent(&mut out, "verticalLabelPosition", Some("bottom"));
            push_if_absent(&mut out, "verticalAlign", Some("top"));
            push_if_absent(&mut out, "html", Some("1"));
            push_if_absent(&mut out, "outlineConnect", Some("0"));
        }
        DiagramShape::Cloud => {
            out.push(("ellipse".into(), None));
            out.push(("shape".into(), Some("cloud".into())));
            push_if_absent(&mut out, "whiteSpace", Some("wrap"));
            push_if_absent(&mut out, "html", Some("1"));
        }
        DiagramShape::Container => {
            let rounded = if node.rounded == Some(false) {
                "0"
            } else {
                "1"
            };
            out.push(("rounded".into(), Some(rounded.into())));
            push_if_absent(&mut out, "whiteSpace", Some("wrap"));
            push_if_absent(&mut out, "html", Some("1"));
            out.push(("container".into(), Some("1".into())));
            push_if_absent(&mut out, "collapsible", Some("0"));
            push_if_absent(&mut out, "verticalAlign", Some("top"));
            push_if_absent(&mut out, "align", Some("left"));
            push_if_absent(&mut out, "spacingLeft", Some("10"));
            push_if_absent(&mut out, "spacingTop", Some("6"));
        }
        DiagramShape::Swimlane => {
            out.push(("swimlane".into(), None));
            push_if_absent(&mut out, "whiteSpace", Some("wrap"));
            push_if_absent(&mut out, "html", Some("1"));
            push_if_absent(&mut out, "startSize", Some("32"));
            if let Some(rounded) = node.rounded {
                out.push((
                    "rounded".into(),
                    Some(if rounded { "1" } else { "0" }.into()),
                ));
            }
        }
        DiagramShape::Note => {
            out.push(("shape".into(), Some("note".into())));
            push_if_absent(&mut out, "whiteSpace", Some("wrap"));
            push_if_absent(&mut out, "html", Some("1"));
            push_if_absent(&mut out, "backgroundOutline", Some("1"));
            push_if_absent(&mut out, "darkOpacity", Some("0.05"));
            push_if_absent(&mut out, "size", Some("15"));
        }
    }

    if let Some(fill) = &node.fill {
        out.push(("fillColor".into(), Some(fill.clone())));
    }
    if let Some(stroke) = &node.stroke {
        out.push(("strokeColor".into(), Some(stroke.clone())));
    }
    if let Some(font_color) = &node.font_color {
        out.push(("fontColor".into(), Some(font_color.clone())));
    }
    if node.dashed {
        out.push(("dashed".into(), Some("1".into())));
    }

    for (k, v) in extra.tokens {
        if is_managed_node_style_token(&k, v.as_deref(), node.shape) {
            continue;
        }
        out.push((k, v));
    }

    let is_html = out
        .iter()
        .rev()
        .find(|(k, v)| v.is_some() && k.eq_ignore_ascii_case("html"))
        .and_then(|(_, v)| v.as_deref())
        == Some("1");
    let mut rendered = String::new();
    for (k, v) in out {
        rendered.push_str(&k);
        if let Some(val) = v {
            rendered.push('=');
            rendered.push_str(&val);
        }
        rendered.push(';');
    }
    (rendered, is_html)
}

fn parse_edge_style(
    raw_style: &str,
) -> (
    EdgeRouting,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    Option<String>,
    bool,
) {
    let entries = StyleEntries::parse(raw_style);
    let is_html = entries.is_html();
    let curved = entries.get("curved") == Some("1");
    let edge_style = entries.get("edgeStyle").map(str::to_ascii_lowercase);
    let routing = if curved {
        EdgeRouting::Curved
    } else if matches!(
        edge_style.as_deref(),
        Some("orthogonaledgestyle" | "elbowedgestyle" | "entityrelationedgestyle" | "segment")
    ) {
        EdgeRouting::Orthogonal
    } else if edge_style.as_deref() == Some("none") || edge_style.is_none() {
        EdgeRouting::Straight
    } else {
        EdgeRouting::Orthogonal
    };

    let start_arrow = entries.get("startArrow").map(str::to_owned);
    let end_arrow = entries.get("endArrow").map(str::to_owned);
    let stroke = entries.get("strokeColor").map(str::to_owned);
    let dashed = entries.get("dashed") == Some("1");

    let extra_tokens: Vec<(String, Option<String>)> = entries
        .tokens
        .into_iter()
        .filter(|(k, v)| !is_managed_edge_style_token(k, v.as_deref()))
        .collect();
    let extra = StyleEntries {
        tokens: extra_tokens,
    }
    .to_string_no_trailing();

    (
        routing,
        start_arrow,
        end_arrow,
        stroke,
        dashed,
        extra,
        is_html,
    )
}

fn is_managed_edge_style_token(key: &str, value: Option<&str>) -> bool {
    let lower = key.to_ascii_lowercase();
    if value.is_none() {
        return false;
    }
    matches!(
        lower.as_str(),
        "edgestyle"
            | "curved"
            | "startarrow"
            | "endarrow"
            | "strokecolor"
            | "dashed"
            | "orthogonalloop"
            | "jettysize"
    ) || (lower == "html" && value == Some("1"))
        || (lower == "rounded" && matches!(value, Some("0" | "1")))
}

fn build_edge_style(edge: &DiagramEdge) -> (String, bool) {
    let extra = edge
        .style
        .as_deref()
        .map(StyleEntries::parse)
        .unwrap_or_default();
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    match edge.routing {
        EdgeRouting::Orthogonal => {
            out.push(("edgeStyle".into(), Some("orthogonalEdgeStyle".into())));
            out.push(("rounded".into(), Some("0".into())));
            out.push(("orthogonalLoop".into(), Some("1".into())));
            out.push(("jettySize".into(), Some("auto".into())));
        }
        EdgeRouting::Curved => {
            out.push(("edgeStyle".into(), Some("orthogonalEdgeStyle".into())));
            out.push(("curved".into(), Some("1".into())));
            out.push(("rounded".into(), Some("1".into())));
            out.push(("orthogonalLoop".into(), Some("1".into())));
            out.push(("jettySize".into(), Some("auto".into())));
        }
        EdgeRouting::Straight => {
            out.push(("edgeStyle".into(), Some("none".into())));
            out.push(("rounded".into(), Some("0".into())));
        }
    }
    if !extra
        .tokens
        .iter()
        .any(|(k, v)| v.is_some() && k.eq_ignore_ascii_case("html"))
    {
        out.push(("html".into(), Some("1".into())));
    }
    if let Some(start) = &edge.start_arrow {
        out.push(("startArrow".into(), Some(start.clone())));
    }
    if let Some(end) = &edge.end_arrow {
        out.push(("endArrow".into(), Some(end.clone())));
    }
    if let Some(stroke) = &edge.stroke {
        out.push(("strokeColor".into(), Some(stroke.clone())));
    }
    if edge.dashed {
        out.push(("dashed".into(), Some("1".into())));
    }
    for (k, v) in extra.tokens {
        if is_managed_edge_style_token(&k, v.as_deref()) {
            continue;
        }
        out.push((k, v));
    }
    let is_html = out
        .iter()
        .rev()
        .find(|(k, v)| v.is_some() && k.eq_ignore_ascii_case("html"))
        .and_then(|(_, v)| v.as_deref())
        == Some("1");
    let mut rendered = String::new();
    for (k, v) in out {
        rendered.push_str(&k);
        if let Some(val) = v {
            rendered.push('=');
            rendered.push_str(&val);
        }
        rendered.push(';');
    }
    (rendered, is_html)
}

// ---------------------------------------------------------------------------
// Lossless `<mxfile>` Document Representation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct MxFileDoc {
    attrs: Vec<(String, String)>,
    pages: Vec<DiagramPageDoc>,
}

#[derive(Debug, Clone)]
struct NodeExtra {
    wrapper_tag: Option<String>,
    wrapper_attrs: Vec<(String, String)>,
    cell_attrs: Vec<(String, String)>,
    geom_attrs: Vec<(String, String)>,
    geom_children: Vec<XmlElement>,
}

impl Default for NodeExtra {
    fn default() -> Self {
        Self {
            wrapper_tag: None,
            wrapper_attrs: Vec::new(),
            cell_attrs: Vec::new(),
            geom_attrs: Vec::new(),
            geom_children: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct EdgeExtra {
    parent: String,
    wrapper_tag: Option<String>,
    wrapper_attrs: Vec<(String, String)>,
    cell_attrs: Vec<(String, String)>,
    geom_attrs: Vec<(String, String)>,
    geom_children: Vec<XmlElement>,
}

impl Default for EdgeExtra {
    fn default() -> Self {
        Self {
            parent: "1".into(),
            wrapper_tag: None,
            wrapper_attrs: Vec::new(),
            cell_attrs: Vec::new(),
            geom_attrs: Vec::new(),
            geom_children: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct DiagramPageDoc {
    id: String,
    name: String,
    diagram_attrs: Vec<(String, String)>,
    model_attrs: Vec<(String, String)>,
    original_model_element: XmlElement,
    modified: bool,
    root_cells: Vec<XmlElement>,
    nodes: Vec<(DiagramNode, NodeExtra)>,
    edges: Vec<(DiagramEdge, EdgeExtra)>,
    other_root_elements: Vec<XmlElement>,
}

impl MxFileDoc {
    fn empty(page_name: Option<&str>) -> Self {
        let name = page_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Page-1")
            .to_owned();
        let page = DiagramPageDoc::empty("page-1".into(), name);
        Self {
            attrs: vec![
                ("host".into(), "PrismLab".into()),
                ("agent".into(), "PrismLab Diagram Studio".into()),
                ("version".into(), "24.7.17".into()),
            ],
            pages: vec![page],
        }
    }

    fn parse(raw_xml: &str) -> Result<Self, E> {
        validate_raw_xml(raw_xml)?;
        let root = XmlParser::new(raw_xml).parse_document()?;
        if root.name == "mxGraphModel" {
            let page = DiagramPageDoc::from_model_element(
                "page-1".into(),
                "Page-1".into(),
                Vec::new(),
                root,
            )?;
            return Ok(Self {
                attrs: vec![
                    ("host".into(), "PrismLab".into()),
                    ("agent".into(), "PrismLab Diagram Studio".into()),
                    ("version".into(), "24.7.17".into()),
                ],
                pages: vec![page],
            });
        }
        if root.name != "mxfile" {
            return Err(E::InvalidInput);
        }
        let mut pages = Vec::new();
        for (idx, child) in root.child_elements().enumerate() {
            if child.name != "diagram" {
                continue;
            }
            if pages.len() >= MAX_PAGES {
                return Err(E::InvalidInput);
            }
            let id = child
                .attr("id")
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("page-{}", idx + 1));
            let name = child
                .attr("name")
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Page-{}", idx + 1));
            let diagram_attrs: Vec<(String, String)> = child
                .attrs
                .iter()
                .filter(|(k, _)| k != "id" && k != "name")
                .cloned()
                .collect();

            let model_el = if let Some(inline_model) =
                child.child_elements().find(|c| c.name == "mxGraphModel")
            {
                inline_model.clone()
            } else {
                let text = child.text_content();
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    default_mx_graph_model()
                } else {
                    let decoded_xml = decode_compressed_diagram(trimmed)?;
                    validate_raw_xml(&decoded_xml)?;
                    let parsed = XmlParser::new(&decoded_xml).parse_document()?;
                    if parsed.name != "mxGraphModel" {
                        return Err(E::InvalidInput);
                    }
                    parsed
                }
            };
            pages.push(DiagramPageDoc::from_model_element(
                id,
                name,
                diagram_attrs,
                model_el,
            )?);
        }
        if pages.is_empty() {
            pages.push(DiagramPageDoc::empty("page-1".into(), "Page-1".into()));
        }
        Ok(Self {
            attrs: root.attrs,
            pages,
        })
    }

    fn find_page_index(&self, selector: Option<&str>) -> Result<usize, E> {
        let Some(sel) = selector.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(0);
        };
        if let Some(pos) = self.pages.iter().position(|p| p.id == sel) {
            return Ok(pos);
        }
        if let Some(pos) = self.pages.iter().position(|p| p.name == sel) {
            return Ok(pos);
        }
        Err(E::NotFound)
    }

    fn page_summaries(&self) -> Vec<DiagramPageSummary> {
        self.pages
            .iter()
            .map(|p| DiagramPageSummary {
                id: p.id.clone(),
                name: p.name.clone(),
                node_count: p.nodes.len(),
                edge_count: p.edges.len(),
            })
            .collect()
    }

    fn serialize_xml(&self) -> Result<String, E> {
        let mut attrs = self.attrs.clone();
        set_or_push_attr(&mut attrs, "pages", &self.pages.len().to_string());
        if !attrs.iter().any(|(k, _)| k == "host") {
            attrs.insert(0, ("host".into(), "PrismLab".into()));
        }
        let mut diagram_children = Vec::with_capacity(self.pages.len());
        for page in &self.pages {
            let mut d_attrs = vec![
                ("id".into(), page.id.clone()),
                ("name".into(), page.name.clone()),
            ];
            d_attrs.extend(page.diagram_attrs.clone());
            let model_el = if page.modified {
                page.to_model_element()
            } else {
                page.original_model_element.clone()
            };
            diagram_children.push(XmlNode::Element(XmlElement {
                name: "diagram".into(),
                attrs: d_attrs,
                children: vec![XmlNode::Element(model_el)],
            }));
        }
        let mxfile = XmlElement {
            name: "mxfile".into(),
            attrs,
            children: diagram_children,
        };
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        serialize_xml_element(&mxfile, 0, &mut out);
        Ok(out)
    }
}

fn set_or_push_attr(attrs: &mut Vec<(String, String)>, key: &str, val: &str) {
    if let Some((_, existing)) = attrs.iter_mut().find(|(k, _)| k == key) {
        *existing = val.to_owned();
    } else {
        attrs.push((key.to_owned(), val.to_owned()));
    }
}

fn default_mx_graph_model() -> XmlElement {
    XmlElement {
        name: "mxGraphModel".into(),
        attrs: default_model_attrs(),
        children: vec![XmlNode::Element(XmlElement {
            name: "root".into(),
            attrs: Vec::new(),
            children: vec![
                XmlNode::Element(XmlElement {
                    name: "mxCell".into(),
                    attrs: vec![("id".into(), "0".into())],
                    children: Vec::new(),
                }),
                XmlNode::Element(XmlElement {
                    name: "mxCell".into(),
                    attrs: vec![("id".into(), "1".into()), ("parent".into(), "0".into())],
                    children: Vec::new(),
                }),
            ],
        })],
    }
}

fn default_model_attrs() -> Vec<(String, String)> {
    vec![
        ("dx".into(), "1200".into()),
        ("dy".into(), "800".into()),
        ("grid".into(), "1".into()),
        ("gridSize".into(), "10".into()),
        ("guides".into(), "1".into()),
        ("tooltips".into(), "1".into()),
        ("connect".into(), "1".into()),
        ("arrows".into(), "1".into()),
        ("fold".into(), "1".into()),
        ("page".into(), "1".into()),
        ("pageScale".into(), "1".into()),
        ("pageWidth".into(), "1169".into()),
        ("pageHeight".into(), "827".into()),
        ("math".into(), "0".into()),
        ("shadow".into(), "0".into()),
    ]
}

impl DiagramPageDoc {
    fn empty(id: String, name: String) -> Self {
        let model_el = default_mx_graph_model();
        Self {
            id,
            name,
            diagram_attrs: Vec::new(),
            model_attrs: default_model_attrs(),
            original_model_element: model_el,
            modified: true,
            root_cells: vec![
                XmlElement {
                    name: "mxCell".into(),
                    attrs: vec![("id".into(), "0".into())],
                    children: Vec::new(),
                },
                XmlElement {
                    name: "mxCell".into(),
                    attrs: vec![("id".into(), "1".into()), ("parent".into(), "0".into())],
                    children: Vec::new(),
                },
            ],
            nodes: Vec::new(),
            edges: Vec::new(),
            other_root_elements: Vec::new(),
        }
    }

    fn from_model_element(
        id: String,
        name: String,
        diagram_attrs: Vec<(String, String)>,
        model_el: XmlElement,
    ) -> Result<Self, E> {
        let model_attrs = if model_el.attrs.is_empty() {
            default_model_attrs()
        } else {
            model_el.attrs.clone()
        };
        let mut root_cells = Vec::new();
        let mut raw_nodes: Vec<(DiagramNode, NodeExtra)> = Vec::new();
        let mut raw_edges: Vec<(DiagramEdge, EdgeExtra)> = Vec::new();
        let mut other_root_elements = Vec::new();
        let mut edge_ids = BTreeSet::new();
        let mut edge_label_cells: Vec<(String, String, XmlElement)> = Vec::new();

        if let Some(root_el) = model_el.child_elements().find(|c| c.name == "root") {
            // First pass: collect edge IDs so edgeLabel children can be recognized.
            for child in root_el.child_elements() {
                if let Some((cell_id, cell)) = unwrap_cell(child)
                    && cell.attr("edge") == Some("1")
                {
                    edge_ids.insert(cell_id.to_owned());
                }
            }

            for child in root_el.child_elements() {
                let Some((cell_id, cell)) = unwrap_cell(child) else {
                    other_root_elements.push(child.clone());
                    continue;
                };
                if cell_id == "0" || cell_id == "1" {
                    root_cells.push(child.clone());
                    continue;
                }
                let is_vertex = cell.attr("vertex") == Some("1");
                let is_edge = cell.attr("edge") == Some("1");
                let style_str = cell.attr("style").unwrap_or("");
                let parent = cell.attr("parent").unwrap_or("1").to_owned();

                if is_vertex
                    && StyleEntries::parse(style_str).has_bare("edgeLabel")
                    && edge_ids.contains(&parent)
                {
                    let raw_val = cell_label_attr(child, cell);
                    let is_html = StyleEntries::parse(style_str).is_html();
                    let label = decode_cell_label(raw_val, is_html);
                    edge_label_cells.push((parent, label, child.clone()));
                    continue;
                }

                if is_edge {
                    if raw_edges.len() + raw_nodes.len() >= MAX_CELLS_PER_PAGE {
                        return Err(E::InvalidInput);
                    }
                    let (routing, start_arrow, end_arrow, stroke, dashed, extra_style, is_html) =
                        parse_edge_style(style_str);
                    let raw_val = cell_label_attr(child, cell);
                    let label = decode_cell_label(raw_val, is_html);
                    let source = cell.attr("source").unwrap_or("").to_owned();
                    let target = cell.attr("target").unwrap_or("").to_owned();
                    let geom = cell.child_elements().find(|c| c.name == "mxGeometry");
                    let (waypoints, geom_attrs, geom_children) = extract_edge_geometry(geom);
                    let extra = EdgeExtra {
                        parent,
                        wrapper_tag: (child.name != "mxCell").then(|| child.name.clone()),
                        wrapper_attrs: wrapper_extra_attrs(child),
                        cell_attrs: cell_extra_attrs(cell, false),
                        geom_attrs,
                        geom_children,
                    };
                    raw_edges.push((
                        DiagramEdge {
                            id: cell_id.to_owned(),
                            source,
                            target,
                            label,
                            routing,
                            start_arrow,
                            end_arrow,
                            stroke,
                            dashed,
                            waypoints,
                            style: extra_style,
                        },
                        extra,
                    ));
                } else if is_vertex {
                    if raw_edges.len() + raw_nodes.len() >= MAX_CELLS_PER_PAGE {
                        return Err(E::InvalidInput);
                    }
                    let (shape, fill, stroke, font_color, dashed, rounded, extra_style, is_html) =
                        parse_node_style(style_str);
                    let raw_val = cell_label_attr(child, cell);
                    let label = decode_cell_label(raw_val, is_html);
                    let geom = cell.child_elements().find(|c| c.name == "mxGeometry");
                    let (x, y, width, height, geom_attrs, geom_children) =
                        extract_node_geometry(geom, shape);
                    let extra = NodeExtra {
                        wrapper_tag: (child.name != "mxCell").then(|| child.name.clone()),
                        wrapper_attrs: wrapper_extra_attrs(child),
                        cell_attrs: cell_extra_attrs(cell, true),
                        geom_attrs,
                        geom_children,
                    };
                    raw_nodes.push((
                        DiagramNode {
                            id: cell_id.to_owned(),
                            label,
                            shape,
                            x,
                            y,
                            width,
                            height,
                            parent,
                            fill,
                            stroke,
                            font_color,
                            dashed,
                            rounded,
                            style: extra_style,
                        },
                        extra,
                    ));
                } else {
                    other_root_elements.push(child.clone());
                }
            }
        }

        // Attach separate draw.io edgeLabel child text onto the owning edge if empty,
        // while retaining the original edgeLabel element in other_root_elements for lossless round-trip.
        for (edge_id, label, el) in edge_label_cells {
            if let Some((edge, _)) = raw_edges.iter_mut().find(|(e, _)| e.id == edge_id)
                && edge.label.is_empty()
                && !label.is_empty()
            {
                edge.label = label;
            }
            other_root_elements.push(el);
        }

        // Ensure standard root cells "0" and "1" exist.
        if !root_cells.iter().any(|c| c.attr("id") == Some("0")) {
            root_cells.insert(
                0,
                XmlElement {
                    name: "mxCell".into(),
                    attrs: vec![("id".into(), "0".into())],
                    children: Vec::new(),
                },
            );
        }
        if !root_cells.iter().any(|c| c.attr("id") == Some("1")) {
            root_cells.push(XmlElement {
                name: "mxCell".into(),
                attrs: vec![("id".into(), "1".into()), ("parent".into(), "0".into())],
                children: Vec::new(),
            });
        }

        // Convert parent-relative XML coordinates into absolute coordinates.
        let rel_map: BTreeMap<String, (f64, f64, String)> = raw_nodes
            .iter()
            .map(|(n, _)| (n.id.clone(), (n.x, n.y, n.parent.clone())))
            .collect();
        let abs_map = compute_absolute_positions(&rel_map);
        for (node, _) in &mut raw_nodes {
            if let Some(&(ax, ay)) = abs_map.get(&node.id) {
                node.x = ax;
                node.y = ay;
            }
        }
        for (edge, extra) in &mut raw_edges {
            if let Some(&(px, py)) = abs_map.get(&extra.parent) {
                for pt in &mut edge.waypoints {
                    pt[0] += px;
                    pt[1] += py;
                }
            }
        }

        Ok(Self {
            id,
            name,
            diagram_attrs,
            model_attrs,
            original_model_element: model_el,
            modified: false,
            root_cells,
            nodes: raw_nodes,
            edges: raw_edges,
            other_root_elements,
        })
    }

    fn to_model(&self, pages: Vec<DiagramPageSummary>) -> DiagramModel {
        DiagramModel {
            page_id: self.id.clone(),
            page_name: self.name.clone(),
            pages,
            nodes: self.nodes.iter().map(|(n, _)| n.clone()).collect(),
            edges: self.edges.iter().map(|(e, _)| e.clone()).collect(),
        }
    }

    fn to_model_element(&self) -> XmlElement {
        let mut root_children = Vec::new();
        for cell in &self.root_cells {
            root_children.push(XmlNode::Element(cell.clone()));
        }

        // Map absolute positions of nodes for converting children back to parent-relative coords.
        let abs_pos: BTreeMap<&str, (f64, f64)> = self
            .nodes
            .iter()
            .map(|(n, _)| (n.id.as_str(), (n.x, n.y)))
            .collect();

        // Order nodes so every parent precedes its children (draw.io z-order requirement).
        let ordered_indices = topological_parent_order(&self.nodes);
        for idx in ordered_indices {
            let (node, extra) = &self.nodes[idx];
            let (px, py) = abs_pos
                .get(node.parent.as_str())
                .copied()
                .unwrap_or((0.0, 0.0));
            let rel_x = clean_coord(node.x - px);
            let rel_y = clean_coord(node.y - py);
            let (style, is_html) = build_node_style(node);
            let encoded_label = encode_cell_label(&node.label, is_html);

            let mut geom_attrs = vec![
                ("x".into(), format_num(rel_x)),
                ("y".into(), format_num(rel_y)),
                ("width".into(), format_num(clean_coord(node.width))),
                ("height".into(), format_num(clean_coord(node.height))),
                ("as".into(), "geometry".into()),
            ];
            for (k, v) in &extra.geom_attrs {
                if !matches!(k.as_str(), "x" | "y" | "width" | "height" | "as") {
                    geom_attrs.push((k.clone(), v.clone()));
                }
            }
            let geom_el = XmlElement {
                name: "mxGeometry".into(),
                attrs: geom_attrs,
                children: extra
                    .geom_children
                    .iter()
                    .cloned()
                    .map(XmlNode::Element)
                    .collect(),
            };

            if let Some(wrapper_tag) = &extra.wrapper_tag {
                let mut w_attrs = vec![
                    ("id".into(), node.id.clone()),
                    ("label".into(), encoded_label),
                ];
                w_attrs.extend(extra.wrapper_attrs.clone());
                let mut cell_attrs = vec![
                    ("style".into(), style),
                    ("vertex".into(), "1".into()),
                    ("parent".into(), node.parent.clone()),
                ];
                cell_attrs.extend(extra.cell_attrs.clone());
                let cell_el = XmlElement {
                    name: "mxCell".into(),
                    attrs: cell_attrs,
                    children: vec![XmlNode::Element(geom_el)],
                };
                root_children.push(XmlNode::Element(XmlElement {
                    name: wrapper_tag.clone(),
                    attrs: w_attrs,
                    children: vec![XmlNode::Element(cell_el)],
                }));
            } else {
                let mut cell_attrs = vec![
                    ("id".into(), node.id.clone()),
                    ("value".into(), encoded_label),
                    ("style".into(), style),
                    ("vertex".into(), "1".into()),
                    ("parent".into(), node.parent.clone()),
                ];
                cell_attrs.extend(extra.cell_attrs.clone());
                root_children.push(XmlNode::Element(XmlElement {
                    name: "mxCell".into(),
                    attrs: cell_attrs,
                    children: vec![XmlNode::Element(geom_el)],
                }));
            }
        }

        for (edge, extra) in &self.edges {
            let (style, is_html) = build_edge_style(edge);
            let encoded_label = encode_cell_label(&edge.label, is_html);
            let (px, py) = abs_pos
                .get(extra.parent.as_str())
                .copied()
                .unwrap_or((0.0, 0.0));

            let mut geom_attrs = vec![
                ("relative".into(), "1".into()),
                ("as".into(), "geometry".into()),
            ];
            for (k, v) in &extra.geom_attrs {
                if !matches!(k.as_str(), "relative" | "as") {
                    geom_attrs.push((k.clone(), v.clone()));
                }
            }
            let mut geom_children: Vec<XmlNode> = extra
                .geom_children
                .iter()
                .cloned()
                .map(XmlNode::Element)
                .collect();
            if !edge.waypoints.is_empty() {
                let points = edge
                    .waypoints
                    .iter()
                    .map(|pt| {
                        XmlNode::Element(XmlElement {
                            name: "mxPoint".into(),
                            attrs: vec![
                                ("x".into(), format_num(clean_coord(pt[0] - px))),
                                ("y".into(), format_num(clean_coord(pt[1] - py))),
                            ],
                            children: Vec::new(),
                        })
                    })
                    .collect();
                geom_children.push(XmlNode::Element(XmlElement {
                    name: "Array".into(),
                    attrs: vec![("as".into(), "points".into())],
                    children: points,
                }));
            }
            let geom_el = XmlElement {
                name: "mxGeometry".into(),
                attrs: geom_attrs,
                children: geom_children,
            };

            if let Some(wrapper_tag) = &extra.wrapper_tag {
                let mut w_attrs = vec![
                    ("id".into(), edge.id.clone()),
                    ("label".into(), encoded_label),
                ];
                w_attrs.extend(extra.wrapper_attrs.clone());
                let mut cell_attrs = vec![
                    ("style".into(), style),
                    ("edge".into(), "1".into()),
                    ("parent".into(), extra.parent.clone()),
                ];
                if !edge.source.is_empty() {
                    cell_attrs.push(("source".into(), edge.source.clone()));
                }
                if !edge.target.is_empty() {
                    cell_attrs.push(("target".into(), edge.target.clone()));
                }
                cell_attrs.extend(extra.cell_attrs.clone());
                let cell_el = XmlElement {
                    name: "mxCell".into(),
                    attrs: cell_attrs,
                    children: vec![XmlNode::Element(geom_el)],
                };
                root_children.push(XmlNode::Element(XmlElement {
                    name: wrapper_tag.clone(),
                    attrs: w_attrs,
                    children: vec![XmlNode::Element(cell_el)],
                }));
            } else {
                let mut cell_attrs = vec![
                    ("id".into(), edge.id.clone()),
                    ("value".into(), encoded_label),
                    ("style".into(), style),
                    ("edge".into(), "1".into()),
                    ("parent".into(), extra.parent.clone()),
                ];
                if !edge.source.is_empty() {
                    cell_attrs.push(("source".into(), edge.source.clone()));
                }
                if !edge.target.is_empty() {
                    cell_attrs.push(("target".into(), edge.target.clone()));
                }
                cell_attrs.extend(extra.cell_attrs.clone());
                root_children.push(XmlNode::Element(XmlElement {
                    name: "mxCell".into(),
                    attrs: cell_attrs,
                    children: vec![XmlNode::Element(geom_el)],
                }));
            }
        }

        for other in &self.other_root_elements {
            root_children.push(XmlNode::Element(other.clone()));
        }

        XmlElement {
            name: "mxGraphModel".into(),
            attrs: self.model_attrs.clone(),
            children: vec![XmlNode::Element(XmlElement {
                name: "root".into(),
                attrs: Vec::new(),
                children: root_children,
            })],
        }
    }
}

fn unwrap_cell(el: &XmlElement) -> Option<(&str, &XmlElement)> {
    if el.name == "mxCell" {
        let id = el.attr("id")?;
        return Some((id, el));
    }
    if matches!(el.name.as_str(), "object" | "UserObject") {
        let id = el.attr("id")?;
        let cell = el.child_elements().find(|c| c.name == "mxCell")?;
        return Some((id, cell));
    }
    None
}

fn cell_label_attr<'a>(outer: &'a XmlElement, cell: &'a XmlElement) -> &'a str {
    if outer.name == "mxCell" {
        cell.attr("value").unwrap_or("")
    } else {
        outer
            .attr("label")
            .or_else(|| cell.attr("value"))
            .unwrap_or("")
    }
}

fn wrapper_extra_attrs(outer: &XmlElement) -> Vec<(String, String)> {
    if outer.name == "mxCell" {
        return Vec::new();
    }
    outer
        .attrs
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "id" | "label"))
        .cloned()
        .collect()
}

fn cell_extra_attrs(cell: &XmlElement, is_vertex: bool) -> Vec<(String, String)> {
    cell.attrs
        .iter()
        .filter(|(k, _)| {
            if is_vertex {
                !matches!(k.as_str(), "id" | "value" | "style" | "vertex" | "parent")
            } else {
                !matches!(
                    k.as_str(),
                    "id" | "value" | "style" | "edge" | "parent" | "source" | "target"
                )
            }
        })
        .cloned()
        .collect()
}

fn extract_node_geometry(
    geom: Option<&XmlElement>,
    shape: DiagramShape,
) -> (f64, f64, f64, f64, Vec<(String, String)>, Vec<XmlElement>) {
    let (def_w, def_h) = shape.default_size();
    let Some(geom) = geom else {
        return (0.0, 0.0, def_w, def_h, Vec::new(), Vec::new());
    };
    let x = geom
        .attr("x")
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);
    let y = geom
        .attr("y")
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);
    let w = geom
        .attr("width")
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(def_w);
    let h = geom
        .attr("height")
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(def_h);
    let extra_attrs = geom
        .attrs
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "x" | "y" | "width" | "height" | "as"))
        .cloned()
        .collect();
    let extra_children = geom.child_elements().cloned().collect();
    (x, y, w, h, extra_attrs, extra_children)
}

fn extract_edge_geometry(
    geom: Option<&XmlElement>,
) -> (Vec<[f64; 2]>, Vec<(String, String)>, Vec<XmlElement>) {
    let Some(geom) = geom else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let mut waypoints = Vec::new();
    let mut extra_children = Vec::new();
    for child in geom.child_elements() {
        if child.name == "Array" && child.attr("as") == Some("points") {
            for pt in child.child_elements() {
                if pt.name == "mxPoint"
                    && let (Some(x), Some(y)) = (
                        pt.attr("x").and_then(|v| v.parse::<f64>().ok()),
                        pt.attr("y").and_then(|v| v.parse::<f64>().ok()),
                    )
                    && x.is_finite()
                    && y.is_finite()
                {
                    waypoints.push([x, y]);
                }
            }
        } else {
            extra_children.push(child.clone());
        }
    }
    let extra_attrs = geom
        .attrs
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "relative" | "as"))
        .cloned()
        .collect();
    (waypoints, extra_attrs, extra_children)
}

fn compute_absolute_positions(
    rel_map: &BTreeMap<String, (f64, f64, String)>,
) -> BTreeMap<String, (f64, f64)> {
    let mut out = BTreeMap::new();
    for id in rel_map.keys() {
        let mut x = 0.0;
        let mut y = 0.0;
        let mut cur = id.as_str();
        let mut visited = BTreeSet::new();
        while let Some((rx, ry, parent)) = rel_map.get(cur) {
            if !visited.insert(cur) || visited.len() > 32 {
                break;
            }
            x += *rx;
            y += *ry;
            if parent == "1" || parent == "0" || !rel_map.contains_key(parent) {
                break;
            }
            cur = parent.as_str();
        }
        out.insert(id.clone(), (clean_coord(x), clean_coord(y)));
    }
    out
}

fn topological_parent_order(nodes: &[(DiagramNode, NodeExtra)]) -> Vec<usize> {
    let id_to_idx: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, (n, _))| (n.id.as_str(), i))
        .collect();
    let mut visited = vec![0u8; nodes.len()];
    let mut order = Vec::with_capacity(nodes.len());

    fn visit(
        idx: usize,
        nodes: &[(DiagramNode, NodeExtra)],
        id_to_idx: &BTreeMap<&str, usize>,
        visited: &mut [u8],
        order: &mut Vec<usize>,
    ) {
        if visited[idx] != 0 {
            return;
        }
        visited[idx] = 1;
        if let Some(&p_idx) = id_to_idx.get(nodes[idx].0.parent.as_str())
            && visited[p_idx] == 0
        {
            visit(p_idx, nodes, id_to_idx, visited, order);
        }
        visited[idx] = 2;
        order.push(idx);
    }

    for i in 0..nodes.len() {
        visit(i, nodes, &id_to_idx, &mut visited, &mut order);
    }
    order
}

fn clean_coord(v: f64) -> f64 {
    let rounded = (v * 100.0).round() / 100.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn format_num(v: f64) -> String {
    let c = clean_coord(v);
    if (c - c.round()).abs() < 1e-6 {
        format!("{}", c.round() as i64)
    } else {
        format!("{c}")
    }
}

// ---------------------------------------------------------------------------
// Structured `ops` Engine + Deterministic Sugiyama-Style Auto-Layout
// ---------------------------------------------------------------------------

impl DiagramPageDoc {
    fn all_used_ids(&self) -> BTreeSet<String> {
        let mut ids: BTreeSet<String> = ["0".to_owned(), "1".to_owned()].into_iter().collect();
        for (n, _) in &self.nodes {
            ids.insert(n.id.clone());
        }
        for (e, _) in &self.edges {
            ids.insert(e.id.clone());
        }
        for other in &self.other_root_elements {
            if let Some(id) = other.attr("id") {
                ids.insert(id.to_owned());
            }
        }
        ids
    }

    fn next_auto_id(&self, prefix: &str) -> String {
        let used = self.all_used_ids();
        let mut n = 1usize;
        loop {
            let candidate = format!("{prefix}{n}");
            if !used.contains(&candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    fn has_node(&self, id: &str) -> bool {
        self.nodes.iter().any(|(n, _)| n.id == id)
    }

    fn default_non_overlapping_pos(&self, width: f64, height: f64, parent: &str) -> (f64, f64) {
        let (base_x, base_y, max_row_x) = if parent != "1"
            && let Some((p, _)) = self.nodes.iter().find(|(n, _)| n.id == parent)
        {
            let header = if p.shape == DiagramShape::Swimlane {
                SWIMLANE_HEADER_HEIGHT
            } else {
                CONTAINER_HEADER_HEIGHT
            };
            (
                p.x + DEFAULT_GROUP_PADDING,
                p.y + header + DEFAULT_GROUP_PADDING,
                p.x + (p.width - DEFAULT_GROUP_PADDING).max(400.0),
            )
        } else {
            (40.0, 40.0, 960.0)
        };

        let siblings: Vec<&DiagramNode> = self
            .nodes
            .iter()
            .filter(|(n, _)| n.parent == parent)
            .map(|(n, _)| n)
            .collect();
        if siblings.is_empty() {
            return (base_x, base_y);
        }

        let gap_x = 40.0;
        let gap_y = 40.0;
        let step_x = (width + gap_x).max(80.0);
        let step_y = (height + gap_y).max(60.0);
        for row in 0..200 {
            let y = base_y + (row as f64) * step_y;
            let mut x = base_x;
            for _ in 0..20 {
                if !siblings
                    .iter()
                    .any(|s| rects_overlap(x, y, width, height, s.x, s.y, s.width, s.height, 16.0))
                {
                    return (clean_coord(x), clean_coord(y));
                }
                x += step_x;
                if x + width > max_row_x && x > base_x + step_x {
                    break;
                }
            }
        }
        let max_y = siblings
            .iter()
            .map(|s| s.y + s.height)
            .fold(base_y, f64::max);
        (clean_coord(base_x), clean_coord(max_y + gap_y))
    }

    fn apply_op(&mut self, op: DiagramOp) -> Result<(), E> {
        match op {
            DiagramOp::AddNodes { nodes } => self.op_add_nodes(nodes),
            DiagramOp::UpdateNodes { nodes } => self.op_update_nodes(nodes),
            DiagramOp::RemoveNodes { ids, cascade_edges } => {
                self.op_remove_nodes(ids, cascade_edges.unwrap_or(true))
            }
            DiagramOp::AddEdges { edges } => self.op_add_edges(edges),
            DiagramOp::UpdateEdges { edges } => self.op_update_edges(edges),
            DiagramOp::RemoveEdges { ids } => self.op_remove_edges(ids),
            DiagramOp::AddGroup {
                id,
                label,
                kind,
                children,
                padding,
                fill,
                stroke,
                font_color,
                dashed,
                style,
            } => self.op_add_group(
                id,
                label,
                kind.unwrap_or_default(),
                children,
                padding.unwrap_or(DEFAULT_GROUP_PADDING),
                fill,
                stroke,
                font_color,
                dashed.unwrap_or(false),
                style,
            ),
            DiagramOp::AutoLayout {
                direction,
                spacing_x,
                spacing_y,
                origin_x,
                origin_y,
            } => self.op_auto_layout(
                direction.unwrap_or_default(),
                spacing_x.unwrap_or(80.0),
                spacing_y.unwrap_or(56.0),
                origin_x.unwrap_or(40.0),
                origin_y.unwrap_or(40.0),
            ),
        }
    }

    fn op_add_nodes(&mut self, specs: Vec<AddNodeSpec>) -> Result<(), E> {
        for spec in specs {
            if self.nodes.len() + self.edges.len() >= MAX_CELLS_PER_PAGE {
                return Err(E::InvalidInput);
            }
            let id = match spec.id {
                Some(id) => {
                    validate_cell_id(&id)?;
                    if self.all_used_ids().contains(&id) {
                        return Err(E::InvalidInput);
                    }
                    id
                }
                None => self.next_auto_id("n"),
            };
            let parent = spec.parent.unwrap_or_else(|| "1".into());
            if parent != "1" && !self.has_node(&parent) {
                return Err(E::InvalidInput);
            }
            let shape = spec.shape.unwrap_or_default();
            let (def_w, def_h) = shape.default_size();
            let width = match spec.width {
                Some(w) => validate_dimension(w)?,
                None => def_w,
            };
            let height = match spec.height {
                Some(h) => validate_dimension(h)?,
                None => def_h,
            };
            let (x, y) = match (spec.x, spec.y) {
                (Some(x), Some(y)) => (validate_coord(x)?, validate_coord(y)?),
                (x_opt, y_opt) => {
                    let (dx, dy) = self.default_non_overlapping_pos(width, height, &parent);
                    (
                        match x_opt {
                            Some(x) => validate_coord(x)?,
                            None => dx,
                        },
                        match y_opt {
                            Some(y) => validate_coord(y)?,
                            None => dy,
                        },
                    )
                }
            };
            if let Some(fill) = &spec.fill {
                validate_style_token_value(fill)?;
            }
            if let Some(stroke) = &spec.stroke {
                validate_style_token_value(stroke)?;
            }
            if let Some(font_color) = &spec.font_color {
                validate_style_token_value(font_color)?;
            }
            if let Some(style) = &spec.style {
                validate_style_safe(style)?;
            }
            let rounded = spec.rounded.or(match shape {
                DiagramShape::Rounded | DiagramShape::Container => Some(true),
                DiagramShape::Rectangle => Some(false),
                _ => None,
            });
            let node = DiagramNode {
                id,
                label: spec.label,
                shape,
                x: clean_coord(x),
                y: clean_coord(y),
                width: clean_coord(width),
                height: clean_coord(height),
                parent,
                fill: spec.fill,
                stroke: spec.stroke,
                font_color: spec.font_color,
                dashed: spec.dashed.unwrap_or(false),
                rounded,
                style: spec.style,
            };
            self.nodes.push((node, NodeExtra::default()));
        }
        Ok(())
    }

    fn op_update_nodes(&mut self, specs: Vec<UpdateNodeSpec>) -> Result<(), E> {
        let explicitly_moved: BTreeSet<String> = specs
            .iter()
            .filter(|s| s.x.is_some() || s.y.is_some())
            .map(|s| s.id.clone())
            .collect();

        for spec in specs {
            let idx = self
                .nodes
                .iter()
                .position(|(n, _)| n.id == spec.id)
                .ok_or(E::NotFound)?;

            if let Some(ref parent) = spec.parent {
                if parent != "1" && !self.has_node(parent) {
                    return Err(E::InvalidInput);
                }
                if parent == &spec.id || self.is_ancestor(&spec.id, parent) {
                    return Err(E::InvalidInput);
                }
            }
            if let Some(x) = spec.x {
                validate_coord(x)?;
            }
            if let Some(y) = spec.y {
                validate_coord(y)?;
            }
            if let Some(w) = spec.width {
                validate_dimension(w)?;
            }
            if let Some(h) = spec.height {
                validate_dimension(h)?;
            }
            if let Some(fill) = &spec.fill {
                validate_style_token_value(fill)?;
            }
            if let Some(stroke) = &spec.stroke {
                validate_style_token_value(stroke)?;
            }
            if let Some(font_color) = &spec.font_color {
                validate_style_token_value(font_color)?;
            }
            if let Some(style) = &spec.style {
                validate_style_safe(style)?;
            }

            let old_x = self.nodes[idx].0.x;
            let old_y = self.nodes[idx].0.y;
            let node = &mut self.nodes[idx].0;
            if let Some(label) = spec.label {
                node.label = label;
            }
            if let Some(shape) = spec.shape {
                node.shape = shape;
                if spec.rounded.is_none() {
                    node.rounded = match shape {
                        DiagramShape::Rounded | DiagramShape::Container => Some(true),
                        DiagramShape::Rectangle => Some(false),
                        _ => node.rounded,
                    };
                }
            }
            if let Some(x) = spec.x {
                node.x = clean_coord(x);
            }
            if let Some(y) = spec.y {
                node.y = clean_coord(y);
            }
            if let Some(w) = spec.width {
                node.width = clean_coord(w);
            }
            if let Some(h) = spec.height {
                node.height = clean_coord(h);
            }
            if let Some(parent) = spec.parent {
                node.parent = parent;
            }
            if let Some(fill) = spec.fill {
                node.fill = Some(fill);
            }
            if let Some(stroke) = spec.stroke {
                node.stroke = Some(stroke);
            }
            if let Some(font_color) = spec.font_color {
                node.font_color = Some(font_color);
            }
            if let Some(dashed) = spec.dashed {
                node.dashed = dashed;
            }
            if let Some(rounded) = spec.rounded {
                node.rounded = Some(rounded);
            }
            if let Some(style) = spec.style {
                node.style = merge_extra_style(node.style.as_deref(), &style);
            }
            let dx = node.x - old_x;
            let dy = node.y - old_y;
            let moved_id = node.id.clone();

            // If a group/container moved, translate descendants that weren't
            // explicitly repositioned in the same operation so they stay inside.
            if dx.abs() > 1e-6 || dy.abs() > 1e-6 {
                let descendants = self.collect_descendants(&moved_id);
                for (child, _) in &mut self.nodes {
                    if descendants.contains(&child.id) && !explicitly_moved.contains(&child.id) {
                        child.x = clean_coord(child.x + dx);
                        child.y = clean_coord(child.y + dy);
                    }
                }
            }
        }
        Ok(())
    }

    fn op_remove_nodes(&mut self, ids: Vec<String>, cascade_edges: bool) -> Result<(), E> {
        let remove_set: BTreeSet<String> = ids.into_iter().collect();
        if remove_set.is_empty() {
            return Ok(());
        }
        // Build fallback parent map for any remaining children of removed groups.
        let parent_of: BTreeMap<String, String> = self
            .nodes
            .iter()
            .map(|(n, _)| (n.id.clone(), n.parent.clone()))
            .collect();
        for (node, _) in &mut self.nodes {
            if !remove_set.contains(&node.id) && remove_set.contains(&node.parent) {
                let mut ancestor = node.parent.as_str();
                let mut steps = 0;
                while remove_set.contains(ancestor) && steps < 32 {
                    ancestor = parent_of.get(ancestor).map(String::as_str).unwrap_or("1");
                    steps += 1;
                }
                node.parent = if remove_set.contains(ancestor) {
                    "1".into()
                } else {
                    ancestor.to_owned()
                };
            }
        }
        self.nodes.retain(|(n, _)| !remove_set.contains(&n.id));
        if cascade_edges {
            let mut removed_edges = BTreeSet::new();
            self.edges.retain(|(e, _)| {
                let drop_it = remove_set.contains(&e.source) || remove_set.contains(&e.target);
                if drop_it {
                    removed_edges.insert(e.id.clone());
                }
                !drop_it
            });
            self.prune_edge_label_cells(&removed_edges);
        }
        Ok(())
    }

    fn op_add_edges(&mut self, specs: Vec<AddEdgeSpec>) -> Result<(), E> {
        for spec in specs {
            if self.nodes.len() + self.edges.len() >= MAX_CELLS_PER_PAGE {
                return Err(E::InvalidInput);
            }
            if !self.has_node(&spec.source) || !self.has_node(&spec.target) {
                return Err(E::InvalidInput);
            }
            let id = match spec.id {
                Some(id) => {
                    validate_cell_id(&id)?;
                    if self.all_used_ids().contains(&id) {
                        return Err(E::InvalidInput);
                    }
                    id
                }
                None => self.next_auto_id("e"),
            };
            if let Some(a) = &spec.start_arrow {
                validate_style_token_value(a)?;
            }
            if let Some(a) = &spec.end_arrow {
                validate_style_token_value(a)?;
            }
            if let Some(s) = &spec.stroke {
                validate_style_token_value(s)?;
            }
            if let Some(st) = &spec.style {
                validate_style_safe(st)?;
            }
            let waypoints = match spec.waypoints {
                Some(pts) => validate_waypoints(pts)?,
                None => Vec::new(),
            };
            let edge = DiagramEdge {
                id,
                source: spec.source,
                target: spec.target,
                label: spec.label.unwrap_or_default(),
                routing: spec.routing.unwrap_or_default(),
                start_arrow: spec.start_arrow,
                end_arrow: spec.end_arrow.or_else(|| Some("classic".into())),
                stroke: spec.stroke,
                dashed: spec.dashed.unwrap_or(false),
                waypoints,
                style: spec.style,
            };
            self.edges.push((edge, EdgeExtra::default()));
        }
        Ok(())
    }

    fn op_update_edges(&mut self, specs: Vec<UpdateEdgeSpec>) -> Result<(), E> {
        let mut relabeled_edges = BTreeSet::new();
        for spec in specs {
            let idx = self
                .edges
                .iter()
                .position(|(e, _)| e.id == spec.id)
                .ok_or(E::NotFound)?;
            if let Some(ref src) = spec.source
                && !self.has_node(src)
            {
                return Err(E::InvalidInput);
            }
            if let Some(ref tgt) = spec.target
                && !self.has_node(tgt)
            {
                return Err(E::InvalidInput);
            }
            if let Some(a) = &spec.start_arrow {
                validate_style_token_value(a)?;
            }
            if let Some(a) = &spec.end_arrow {
                validate_style_token_value(a)?;
            }
            if let Some(s) = &spec.stroke {
                validate_style_token_value(s)?;
            }
            if let Some(st) = &spec.style {
                validate_style_safe(st)?;
            }
            let validated_waypoints = match spec.waypoints {
                Some(pts) => Some(validate_waypoints(pts)?),
                None => None,
            };

            let edge = &mut self.edges[idx].0;
            if let Some(src) = spec.source {
                edge.source = src;
            }
            if let Some(tgt) = spec.target {
                edge.target = tgt;
            }
            if let Some(label) = spec.label {
                edge.label = label;
                relabeled_edges.insert(edge.id.clone());
            }
            if let Some(routing) = spec.routing {
                edge.routing = routing;
            }
            if let Some(start_arrow) = spec.start_arrow {
                edge.start_arrow = Some(start_arrow);
            }
            if let Some(end_arrow) = spec.end_arrow {
                edge.end_arrow = Some(end_arrow);
            }
            if let Some(stroke) = spec.stroke {
                edge.stroke = Some(stroke);
            }
            if let Some(dashed) = spec.dashed {
                edge.dashed = dashed;
            }
            if let Some(waypoints) = validated_waypoints {
                edge.waypoints = waypoints;
            }
            if let Some(style) = spec.style {
                edge.style = merge_extra_style(edge.style.as_deref(), &style);
            }
        }
        if !relabeled_edges.is_empty() {
            self.prune_edge_label_cells(&relabeled_edges);
        }
        Ok(())
    }

    fn op_remove_edges(&mut self, ids: Vec<String>) -> Result<(), E> {
        let remove_set: BTreeSet<String> = ids.into_iter().collect();
        if remove_set.is_empty() {
            return Ok(());
        }
        self.edges.retain(|(e, _)| !remove_set.contains(&e.id));
        self.prune_edge_label_cells(&remove_set);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn op_add_group(
        &mut self,
        id: Option<String>,
        label: String,
        kind: GroupKind,
        children: Vec<String>,
        padding: f64,
        fill: Option<String>,
        stroke: Option<String>,
        font_color: Option<String>,
        dashed: bool,
        style: Option<String>,
    ) -> Result<(), E> {
        if children.is_empty() || !padding.is_finite() || !(0.0..=500.0).contains(&padding) {
            return Err(E::InvalidInput);
        }
        let group_id = match id {
            Some(id) => {
                validate_cell_id(&id)?;
                if self.all_used_ids().contains(&id) {
                    return Err(E::InvalidInput);
                }
                id
            }
            None => self.next_auto_id("g"),
        };
        if let Some(ref f) = fill {
            validate_style_token_value(f)?;
        }
        if let Some(ref s) = stroke {
            validate_style_token_value(s)?;
        }
        if let Some(ref fc) = font_color {
            validate_style_token_value(fc)?;
        }
        if let Some(ref st) = style {
            validate_style_safe(st)?;
        }

        let child_set: BTreeSet<String> = children.into_iter().collect();
        let mut child_parents = BTreeSet::new();
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;

        for cid in &child_set {
            let (node, _) = self
                .nodes
                .iter()
                .find(|(n, _)| &n.id == cid)
                .ok_or(E::NotFound)?;
            child_parents.insert(node.parent.clone());
            min_x = min_x.min(node.x);
            min_y = min_y.min(node.y);
            max_x = max_x.max(node.x + node.width);
            max_y = max_y.max(node.y + node.height);
        }

        let group_parent = if child_parents.len() == 1 {
            let only = child_parents
                .into_iter()
                .next()
                .unwrap_or_else(|| "1".into());
            if child_set.contains(&only) {
                "1".into()
            } else {
                only
            }
        } else {
            "1".into()
        };

        let header = match kind {
            GroupKind::Swimlane => SWIMLANE_HEADER_HEIGHT,
            GroupKind::Container => {
                if label.trim().is_empty() {
                    0.0
                } else {
                    CONTAINER_HEADER_HEIGHT
                }
            }
        };
        let gx = clean_coord(min_x - padding);
        let gy = clean_coord(min_y - padding - header);
        let gw = clean_coord((max_x - min_x) + 2.0 * padding).max(120.0);
        let gh = clean_coord((max_y - min_y) + 2.0 * padding + header).max(80.0);

        let shape = kind.into_shape();
        let group_node = DiagramNode {
            id: group_id.clone(),
            label,
            shape,
            x: gx,
            y: gy,
            width: gw,
            height: gh,
            parent: group_parent,
            fill,
            stroke,
            font_color,
            dashed,
            rounded: (shape == DiagramShape::Container).then_some(true),
            style,
        };

        for (node, _) in &mut self.nodes {
            if child_set.contains(&node.id) {
                node.parent = group_id.clone();
            }
        }
        self.nodes.push((group_node, NodeExtra::default()));
        Ok(())
    }

    fn op_auto_layout(
        &mut self,
        direction: LayoutDirection,
        spacing_x: f64,
        spacing_y: f64,
        origin_x: f64,
        origin_y: f64,
    ) -> Result<(), E> {
        if !spacing_x.is_finite()
            || !spacing_y.is_finite()
            || !origin_x.is_finite()
            || !origin_y.is_finite()
            || !(16.0..=2000.0).contains(&spacing_x)
            || !(16.0..=2000.0).contains(&spacing_y)
            || origin_x.abs() > MAX_COORD
            || origin_y.abs() > MAX_COORD
        {
            return Err(E::InvalidInput);
        }
        if self.nodes.is_empty() {
            return Ok(());
        }

        // Step 1: Layout children inside nested groups bottom-up, resizing each
        // group to tightly wrap its laid-out children.
        let group_ids_bottom_up = self.groups_bottom_up();
        for gid in group_ids_bottom_up {
            self.layout_children_of(
                &gid,
                direction,
                (spacing_x * 0.75).max(32.0),
                (spacing_y * 0.75).max(28.0),
            );
        }

        // Step 2: Layout all root-level nodes/groups cleanly without overlap.
        self.layout_root_items(direction, spacing_x, spacing_y, origin_x, origin_y);

        // Clear stale manual waypoints so draw.io re-routes orthogonal edges cleanly.
        for (edge, _) in &mut self.edges {
            edge.waypoints.clear();
        }
        Ok(())
    }

    fn is_ancestor(&self, possible_ancestor: &str, node_id: &str) -> bool {
        let Some((first, _)) = self.nodes.iter().find(|(n, _)| n.id == node_id) else {
            return false;
        };
        let mut cur = first.parent.as_str();
        let mut steps = 0;
        while steps < 64 {
            if cur == possible_ancestor {
                return true;
            }
            if cur == "1" || cur == "0" {
                return false;
            }
            let Some((node, _)) = self.nodes.iter().find(|(n, _)| n.id == cur) else {
                return false;
            };
            cur = node.parent.as_str();
            steps += 1;
        }
        false
    }

    fn collect_descendants(&self, root_id: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut queue = VecDeque::new();
        queue.push_back(root_id.to_owned());
        while let Some(cur) = queue.pop_front() {
            for (n, _) in &self.nodes {
                if n.parent == cur && out.insert(n.id.clone()) {
                    queue.push_back(n.id.clone());
                }
            }
        }
        out
    }

    fn prune_edge_label_cells(&mut self, edge_ids: &BTreeSet<String>) {
        self.other_root_elements.retain(|el| {
            let Some((_, cell)) = unwrap_cell(el) else {
                return true;
            };
            let is_edge_label = cell
                .attr("style")
                .is_some_and(|st| StyleEntries::parse(st).has_bare("edgeLabel"));
            let owned = cell.attr("parent").is_some_and(|p| edge_ids.contains(p));
            !(is_edge_label && owned)
        });
    }

    fn groups_bottom_up(&self) -> Vec<String> {
        let mut children_by_parent: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (n, _) in &self.nodes {
            children_by_parent
                .entry(n.parent.as_str())
                .or_default()
                .push(n.id.as_str());
        }
        let mut depth_map: Vec<(usize, usize, String)> = Vec::new();
        for (idx, (n, _)) in self.nodes.iter().enumerate() {
            if !children_by_parent.contains_key(n.id.as_str()) {
                continue;
            }
            let mut d = 0usize;
            let mut cur = n.parent.as_str();
            while d < 32 {
                let Some((p, _)) = self.nodes.iter().find(|(x, _)| x.id == cur) else {
                    break;
                };
                d += 1;
                cur = p.parent.as_str();
            }
            depth_map.push((d, idx, n.id.clone()));
        }
        // Deepest groups first, breaking ties deterministically by node order.
        depth_map.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        depth_map.into_iter().map(|(_, _, id)| id).collect()
    }

    fn layout_children_of(
        &mut self,
        group_id: &str,
        direction: LayoutDirection,
        spacing_x: f64,
        spacing_y: f64,
    ) {
        let Some(group_idx) = self.nodes.iter().position(|(n, _)| n.id == group_id) else {
            return;
        };
        let direct_children: Vec<usize> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, (n, _))| n.parent == group_id)
            .map(|(i, _)| i)
            .collect();
        if direct_children.is_empty() {
            return;
        }
        let group_shape = self.nodes[group_idx].0.shape;
        let group_labeled = !self.nodes[group_idx].0.label.trim().is_empty();
        let header = if group_shape == DiagramShape::Swimlane {
            SWIMLANE_HEADER_HEIGHT
        } else if group_shape.is_group() && group_labeled {
            CONTAINER_HEADER_HEIGHT
        } else {
            0.0
        };
        let pad = DEFAULT_GROUP_PADDING;
        let gx = self.nodes[group_idx].0.x;
        let gy = self.nodes[group_idx].0.y;

        self.layout_subset(
            &direct_children,
            direction,
            spacing_x,
            spacing_y,
            gx + pad,
            gy + header + pad,
        );

        let mut max_x = gx + pad;
        let mut max_y = gy + header + pad;
        for &ci in &direct_children {
            let n = &self.nodes[ci].0;
            max_x = max_x.max(n.x + n.width);
            max_y = max_y.max(n.y + n.height);
        }
        self.nodes[group_idx].0.width = clean_coord((max_x - gx) + pad).max(140.0);
        self.nodes[group_idx].0.height = clean_coord((max_y - gy) + pad).max(90.0);
    }

    fn layout_root_items(
        &mut self,
        direction: LayoutDirection,
        spacing_x: f64,
        spacing_y: f64,
        origin_x: f64,
        origin_y: f64,
    ) {
        let node_ids: BTreeSet<&str> = self.nodes.iter().map(|(n, _)| n.id.as_str()).collect();
        let root_indices: Vec<usize> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, (n, _))| !node_ids.contains(n.parent.as_str()))
            .map(|(i, _)| i)
            .collect();
        if root_indices.is_empty() {
            return;
        }
        self.layout_subset(
            &root_indices,
            direction,
            spacing_x,
            spacing_y,
            origin_x,
            origin_y,
        );
    }

    fn layout_subset(
        &mut self,
        subset: &[usize],
        direction: LayoutDirection,
        spacing_x: f64,
        spacing_y: f64,
        origin_x: f64,
        origin_y: f64,
    ) {
        let n = subset.len();
        if n == 0 {
            return;
        }
        // Map any node ID (including descendants) to its owning slot 0..n in `subset`.
        let mut id_to_slot: BTreeMap<String, usize> = BTreeMap::new();
        for (slot, &node_idx) in subset.iter().enumerate() {
            let id = self.nodes[node_idx].0.id.clone();
            id_to_slot.insert(id.clone(), slot);
            for desc in self.collect_descendants(&id) {
                id_to_slot.insert(desc, slot);
            }
        }

        // Build deduplicated directed adjacency list among the subset slots.
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut seen_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
        for (edge, _) in &self.edges {
            if let (Some(&u), Some(&v)) =
                (id_to_slot.get(&edge.source), id_to_slot.get(&edge.target))
                && u != v
                && seen_edges.insert((u, v))
            {
                adj[u].push(v);
            }
        }
        for neighbors in &mut adj {
            neighbors.sort_unstable();
        }

        // Cycle breaking via deterministic DFS starting from zero-indegree nodes.
        let mut raw_indeg = vec![0usize; n];
        for neighbors in &adj {
            for &v in neighbors {
                raw_indeg[v] += 1;
            }
        }
        let mut start_order: Vec<usize> = (0..n).collect();
        start_order.sort_by_key(|&u| (raw_indeg[u] > 0, u));

        let mut dfs_state = vec![0u8; n];
        let mut back_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
        fn dfs_break_cycles(
            u: usize,
            adj: &[Vec<usize>],
            state: &mut [u8],
            back_edges: &mut BTreeSet<(usize, usize)>,
        ) {
            state[u] = 1;
            for &v in &adj[u] {
                if state[v] == 1 {
                    back_edges.insert((u, v));
                } else if state[v] == 0 {
                    dfs_break_cycles(v, adj, state, back_edges);
                }
            }
            state[u] = 2;
        }
        for u in start_order {
            if dfs_state[u] == 0 {
                dfs_break_cycles(u, &adj, &mut dfs_state, &mut back_edges);
            }
        }

        // Build DAG adjacency + reverse adjacency + in-degrees.
        let mut dag_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut dag_rev: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut indeg = vec![0usize; n];
        for (u, neighbors) in adj.iter().enumerate() {
            for &v in neighbors {
                if !back_edges.contains(&(u, v)) {
                    dag_adj[u].push(v);
                    dag_rev[v].push(u);
                    indeg[v] += 1;
                }
            }
        }

        // Kahn topological sort with deterministic BTreeSet queue.
        let mut ready: BTreeSet<usize> = (0..n).filter(|&u| indeg[u] == 0).collect();
        let mut topo = Vec::with_capacity(n);
        while let Some(u) = ready.pop_first() {
            topo.push(u);
            for &v in &dag_adj[u] {
                indeg[v] -= 1;
                if indeg[v] == 0 {
                    ready.insert(v);
                }
            }
        }
        // Fallback safety in case anything was missed.
        if topo.len() < n {
            let in_topo: BTreeSet<usize> = topo.iter().copied().collect();
            for u in 0..n {
                if !in_topo.contains(&u) {
                    topo.push(u);
                }
            }
        }

        // Longest-path layering.
        let mut layer = vec![0usize; n];
        for &u in &topo {
            for &v in &dag_adj[u] {
                if layer[v] < layer[u] + 1 {
                    layer[v] = layer[u] + 1;
                }
            }
        }
        let max_layer = layer.iter().copied().max().unwrap_or(0);
        let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_layer + 1];
        for u in 0..n {
            layers[layer[u]].push(u);
        }

        // 2-pass Sugiyama barycenter crossing reduction (forward + backward).
        for _ in 0..2 {
            for l in 1..layers.len() {
                let prev_pos: BTreeMap<usize, usize> = layers[l - 1]
                    .iter()
                    .enumerate()
                    .map(|(p, &u)| (u, p))
                    .collect();
                layers[l].sort_by(|&a, &b| {
                    let ba = barycenter(&dag_rev[a], &prev_pos);
                    let bb = barycenter(&dag_rev[b], &prev_pos);
                    ba.partial_cmp(&bb)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.cmp(&b))
                });
            }
            for l in (0..layers.len().saturating_sub(1)).rev() {
                let next_pos: BTreeMap<usize, usize> = layers[l + 1]
                    .iter()
                    .enumerate()
                    .map(|(p, &u)| (u, p))
                    .collect();
                layers[l].sort_by(|&a, &b| {
                    let ba = barycenter(&dag_adj[a], &next_pos);
                    let bb = barycenter(&dag_adj[b], &next_pos);
                    ba.partial_cmp(&bb)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.cmp(&b))
                });
            }
        }

        // Compute deterministic non-overlapping coordinates.
        let mut new_pos = vec![(0.0f64, 0.0f64); n];
        match direction {
            LayoutDirection::LR => {
                let col_widths: Vec<f64> = layers
                    .iter()
                    .map(|col| {
                        col.iter()
                            .map(|&s| self.nodes[subset[s]].0.width)
                            .fold(0.0f64, f64::max)
                    })
                    .collect();
                let col_heights: Vec<f64> = layers
                    .iter()
                    .map(|col| {
                        let sum: f64 = col.iter().map(|&s| self.nodes[subset[s]].0.height).sum();
                        sum + spacing_y * (col.len().saturating_sub(1) as f64)
                    })
                    .collect();
                let max_h = col_heights.iter().copied().fold(0.0f64, f64::max);

                let mut cur_x = origin_x;
                for (l, col) in layers.iter().enumerate() {
                    let col_w = col_widths[l];
                    let mut cur_y = origin_y + ((max_h - col_heights[l]) / 2.0).max(0.0);
                    for &s in col {
                        let node = &self.nodes[subset[s]].0;
                        let x = (cur_x + (col_w - node.width) / 2.0).round();
                        let y = cur_y.round();
                        new_pos[s] = (x, y);
                        cur_y += node.height + spacing_y;
                    }
                    cur_x += col_w + spacing_x;
                }
            }
            LayoutDirection::TB => {
                let row_heights: Vec<f64> = layers
                    .iter()
                    .map(|row| {
                        row.iter()
                            .map(|&s| self.nodes[subset[s]].0.height)
                            .fold(0.0f64, f64::max)
                    })
                    .collect();
                let row_widths: Vec<f64> = layers
                    .iter()
                    .map(|row| {
                        let sum: f64 = row.iter().map(|&s| self.nodes[subset[s]].0.width).sum();
                        sum + spacing_x * (row.len().saturating_sub(1) as f64)
                    })
                    .collect();
                let max_w = row_widths.iter().copied().fold(0.0f64, f64::max);

                let mut cur_y = origin_y;
                for (l, row) in layers.iter().enumerate() {
                    let row_h = row_heights[l];
                    let mut cur_x = origin_x + ((max_w - row_widths[l]) / 2.0).max(0.0);
                    for &s in row {
                        let node = &self.nodes[subset[s]].0;
                        let x = cur_x.round();
                        let y = (cur_y + (row_h - node.height) / 2.0).round();
                        new_pos[s] = (x, y);
                        cur_x += node.width + spacing_x;
                    }
                    cur_y += row_h + spacing_y;
                }
            }
        }

        // Apply new positions and shift each moved group's descendants rigidly.
        for (slot, &node_idx) in subset.iter().enumerate() {
            let (nx, ny) = new_pos[slot];
            let dx = nx - self.nodes[node_idx].0.x;
            let dy = ny - self.nodes[node_idx].0.y;
            let moved_id = self.nodes[node_idx].0.id.clone();
            self.nodes[node_idx].0.x = clean_coord(nx);
            self.nodes[node_idx].0.y = clean_coord(ny);
            if dx.abs() > 1e-6 || dy.abs() > 1e-6 {
                let descendants = self.collect_descendants(&moved_id);
                for (child, _) in &mut self.nodes {
                    if descendants.contains(&child.id) {
                        child.x = clean_coord(child.x + dx);
                        child.y = clean_coord(child.y + dy);
                    }
                }
            }
        }
    }
}

fn barycenter(neighbors: &[usize], pos_map: &BTreeMap<usize, usize>) -> f64 {
    let mut sum = 0.0;
    let mut count = 0usize;
    for nb in neighbors {
        if let Some(&pos) = pos_map.get(nb) {
            sum += pos as f64;
            count += 1;
        }
    }
    if count == 0 {
        f64::INFINITY
    } else {
        sum / (count as f64)
    }
}

#[allow(clippy::too_many_arguments)]
fn rects_overlap(
    ax: f64,
    ay: f64,
    aw: f64,
    ah: f64,
    bx: f64,
    by: f64,
    bw: f64,
    bh: f64,
    margin: f64,
) -> bool {
    ax < bx + bw + margin && ax + aw + margin > bx && ay < by + bh + margin && ay + ah + margin > by
}

fn validate_waypoints(pts: Vec<[f64; 2]>) -> Result<Vec<[f64; 2]>, E> {
    if pts.len() > 64 {
        return Err(E::InvalidInput);
    }
    let mut out = Vec::with_capacity(pts.len());
    for pt in pts {
        out.push([
            clean_coord(validate_coord(pt[0])?),
            clean_coord(validate_coord(pt[1])?),
        ]);
    }
    Ok(out)
}

fn merge_extra_style(existing: Option<&str>, patch: &str) -> Option<String> {
    let mut base = existing.map(StyleEntries::parse).unwrap_or_default();
    let incoming = StyleEntries::parse(patch);
    for (k, v) in incoming.tokens {
        if let Some(slot) = base
            .tokens
            .iter_mut()
            .find(|(bk, bv)| bk.eq_ignore_ascii_case(&k) && bv.is_some() == v.is_some())
        {
            slot.1 = v;
        } else {
            base.tokens.push((k, v));
        }
    }
    base.to_string_no_trailing()
}
