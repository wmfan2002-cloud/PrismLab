use prismlab_domain::{RunRecord, TaskId};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use super::{Database, decode, load};
use crate::{
    ApplicationError as E, MaterialIndex, MaterialIndexContent, MaterialInputGroup, MaterialRef,
    RunMaterialIndex, RunMaterialPage, TaskMaterialPage,
    materials::{material_inputs_editable, material_version},
};

const OUTPUT_BYTES: usize = 128 * 1024;
const GROUP_BYTES: usize = 320 * 1024;
const RUN_INDEX_BYTES: usize = 128 * 1024;
// The bridge encloses the serialized page in an MCP text string. Reserve space
// for its JSON-RPC envelope rather than checking only the unescaped inner JSON.
const MCP_TEXT_BYTES: usize = 1024 * 1024 - 4096;

const INDEX_SELECT: &str = "SELECT v.material_id,v.version,m.version,
 json_extract(v.record,'$.view.title'),json_extract(v.record,'$.view.category'),
 json_extract(v.record,'$.view.kind'),json_extract(v.record,'$.view.created_at_ms'),
 json_extract(v.record,'$.view.origin') IS NOT NULL,
 json_extract(v.record,'$.view.content.preview'),
 json_extract(v.record,'$.view.content.media_type')
 FROM material_versions v JOIN materials m ON m.id=v.material_id";

fn index_row(row: &Row<'_>) -> rusqlite::Result<MaterialIndex> {
    Ok(MaterialIndex {
        material_id: row.get(0)?,
        version: row.get::<_, u64>(1)?.to_string(),
        latest_version: row.get::<_, u64>(2)?.to_string(),
        title: row.get(3)?,
        category: row.get(4)?,
        kind: row.get(5)?,
        created_at_ms: row.get(6)?,
        has_origin: row.get(7)?,
        content: MaterialIndexContent {
            preview: row.get(8)?,
            media_type: row.get(9)?,
        },
    })
}

fn encoded_size(value: &impl Serialize) -> Result<usize, E> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|_| E::CorruptStore)
}

fn fits_mcp(value: &impl Serialize) -> Result<bool, E> {
    let text = serde_json::to_string(value).map_err(|_| E::CorruptStore)?;
    Ok(encoded_size(&text)? <= MCP_TEXT_BYTES)
}

fn counts(connection: &Connection, task: &str, run: &str) -> Result<(u64, u64), E> {
    Ok((
        connection.query_row(
            "SELECT count(*) FROM run_material_input_groups WHERE task_id=?1 AND run_id=?2",
            params![task, run],
            |row| row.get(0),
        )?,
        output_count(connection, task, run)?,
    ))
}

fn output_count(connection: &Connection, task: &str, run: &str) -> Result<u64, E> {
    Ok(connection.query_row(
        "SELECT count(*) FROM material_versions WHERE task_id=?1 AND run_id=?2",
        params![task, run],
        |row| row.get(0),
    )?)
}

fn output_cursor(task: &str, run: &str, item: &MaterialIndex) -> Result<String, E> {
    let bytes = serde_json::to_vec(&(task, run, &item.material_id, &item.version))
        .map_err(|_| E::CorruptStore)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(3 + bytes.len() * 2);
    result.push_str("m1-");
    for byte in bytes {
        result.push(HEX[(byte >> 4) as usize] as char);
        result.push(HEX[(byte & 15) as usize] as char);
    }
    Ok(result)
}

fn read_output_cursor(value: &str, task: &str, run: &str) -> Result<(String, u64), E> {
    let hex = value.strip_prefix("m1-").ok_or(E::InvalidInput)?;
    if hex.is_empty() || hex.len() % 2 != 0 {
        return Err(E::InvalidInput);
    }
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(E::InvalidInput),
    };
    let bytes = hex
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| Ok(digit(pair[0])? * 16 + digit(pair[1])?))
        .collect::<Result<Vec<_>, E>>()?;
    let (saved_task, saved_run, material, version): (String, String, String, String) =
        serde_json::from_slice(&bytes).map_err(|_| E::InvalidInput)?;
    if saved_task != task || saved_run != run {
        return Err(E::InvalidInput);
    }
    crate::customization::identifier(&material).map_err(|_| E::InvalidInput)?;
    Ok((material, material_version(&version)?))
}

fn current_inputs(
    connection: &Connection,
    task: &str,
    revision: u32,
) -> Result<(String, Vec<MaterialIndex>), E> {
    let selected: Option<(u64, String)> = connection
        .query_row(
            "SELECT version,refs FROM task_material_inputs WHERE task_id=?1 AND revision=?2",
            params![task, revision],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((version, record)) = selected else {
        return Ok(("0".into(), vec![]));
    };
    let references: Vec<MaterialRef> = decode(&record)?;
    crate::validate_material_refs(&references).map_err(|_| E::CorruptStore)?;
    let mut statement = connection.prepare(&format!(
        "{INDEX_SELECT} WHERE v.material_id=?1 AND v.version=?2"
    ))?;
    let inputs = references
        .iter()
        .map(|reference| {
            statement
                .query_row(
                    params![reference.material_id, material_version(&reference.version)?],
                    index_row,
                )
                .optional()?
                .ok_or(E::CorruptStore)
        })
        .collect::<Result<Vec<_>, E>>()?;
    Ok((version.to_string(), inputs))
}

fn input_groups(
    connection: &Connection,
    task: &str,
    run: &RunRecord,
    before: Option<u32>,
    limit: u16,
) -> Result<(Vec<MaterialInputGroup>, Option<u32>), E> {
    let mut statement = connection.prepare(
        "SELECT revision,record FROM run_material_input_groups
         WHERE task_id=?1 AND run_id=?2 AND (?3 IS NULL OR revision<?3)
         ORDER BY revision DESC LIMIT ?4",
    )?;
    let mut result = vec![];
    let mut bytes = 2usize;
    let mut more = false;
    for row in statement.query_map(
        params![task, run.id.as_str(), before, u32::from(limit) + 1],
        |row| Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?)),
    )? {
        let (revision, record) = row?;
        let mut group: MaterialInputGroup = decode(&record)?;
        if group.revision != revision || group.inputs.len() > 100 {
            return Err(E::CorruptStore);
        }
        group.revision_adopted = run
            .adopted_revisions
            .iter()
            .any(|adopted| adopted.get() == revision);
        let size = encoded_size(&group)? + 1;
        if result.len() == usize::from(limit) || (!result.is_empty() && bytes + size > GROUP_BYTES)
        {
            more = true;
            break;
        }
        // A group is one coherent frozen set. Permit one group beyond the soft
        // budget, then check the actual escaped MCP payload before returning.
        bytes += size;
        result.push(group);
    }
    let next_before = more.then(|| result.last().expect("a page contains its cursor").revision);
    Ok((result, next_before))
}

fn outputs(
    connection: &Connection,
    task: &str,
    run: &str,
    after: Option<(String, u64)>,
    limit: u16,
) -> Result<(Vec<MaterialIndex>, Option<String>), E> {
    let mut statement = connection.prepare(&format!(
        "{INDEX_SELECT} WHERE v.task_id=?1 AND v.run_id=?2
         AND (?3 IS NULL OR v.material_id>?3 OR (v.material_id=?3 AND v.version>?4))
         ORDER BY v.material_id,v.version LIMIT ?5"
    ))?;
    let mut result = vec![];
    let mut bytes = 2usize;
    let mut more = false;
    for row in statement.query_map(
        params![
            task,
            run,
            after.as_ref().map(|value| value.0.as_str()),
            after.as_ref().map(|value| value.1),
            u32::from(limit) + 1
        ],
        index_row,
    )? {
        let item = row?;
        let size = encoded_size(&item)? + 1;
        if result.len() == usize::from(limit) || (!result.is_empty() && bytes + size > OUTPUT_BYTES)
        {
            more = true;
            break;
        }
        bytes += size;
        result.push(item);
    }
    let next_after = if more {
        Some(output_cursor(
            task,
            run,
            result.last().expect("a page contains its cursor"),
        )?)
    } else {
        None
    };
    Ok((result, next_after))
}

impl Database {
    pub(crate) fn task_material_page(
        &self,
        task: &TaskId,
        after: Option<&str>,
        limit: u16,
    ) -> Result<TaskMaterialPage, E> {
        let transaction = self.connection.unchecked_transaction()?;
        let view = load(&transaction, &self.project, task.as_str())?;
        let revision = view.task.current_revision().number.get();
        let (version, inputs) = current_inputs(&transaction, task.as_str(), revision)?;
        let all = view.task.runs();
        let end = match after {
            Some(after) => all
                .iter()
                .position(|run| run.id.as_str() == after)
                .ok_or(E::InvalidInput)?,
            None => all.len(),
        };
        let mut runs = vec![];
        let mut bytes = 2usize;
        let mut more = false;
        for run in all[..end].iter().rev() {
            let (input_groups_total, outputs_total) =
                counts(&transaction, task.as_str(), run.id.as_str())?;
            let item = RunMaterialIndex {
                run_id: run.id.as_str().into(),
                revision: run.dispatched_revision.get(),
                adopted_revision: run.revision_for_progress().get(),
                input_groups_total,
                outputs_total,
            };
            let size = encoded_size(&item)? + 1;
            if runs.len() == usize::from(limit)
                || (!runs.is_empty() && bytes + size > RUN_INDEX_BYTES)
            {
                more = true;
                break;
            }
            bytes += size;
            runs.push(item);
        }
        let runs_next_after = more.then(|| {
            runs.last()
                .expect("a page contains its cursor")
                .run_id
                .clone()
        });
        let editable = material_inputs_editable(&view.task);
        let result = TaskMaterialPage {
            task_id: task.as_str().into(),
            task_version: view.version.to_string(),
            revision,
            version,
            inputs,
            editable,
            edit_blocker: (!editable).then(|| {
                "当前要求的输入已冻结或任务状态不允许编辑；新要求获准执行前可选择其输入。".into()
            }),
            runs,
            runs_total: all.len() as u64,
            runs_next_after,
        };
        if !fits_mcp(&result)? {
            return Err(E::CorruptStore);
        }
        transaction.commit()?;
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_material_page(
        &self,
        task: &TaskId,
        run: &str,
        input_before: Option<u32>,
        input_limit: u16,
        outputs_after: Option<&str>,
        outputs_limit: u16,
    ) -> Result<RunMaterialPage, E> {
        let after = outputs_after
            .map(|value| read_output_cursor(value, task.as_str(), run))
            .transpose()?;
        let transaction = self.connection.unchecked_transaction()?;
        let view = load(&transaction, &self.project, task.as_str())?;
        let domain_run = view
            .task
            .runs()
            .iter()
            .find(|value| value.id.as_str() == run)
            .ok_or(E::NotFound)?;
        let (input_groups_total, outputs_total) = counts(&transaction, task.as_str(), run)?;
        let (input_groups, input_groups_next_before) = input_groups(
            &transaction,
            task.as_str(),
            domain_run,
            input_before,
            input_limit,
        )?;
        let (outputs, outputs_next_after) =
            outputs(&transaction, task.as_str(), run, after, outputs_limit)?;
        let mut result = RunMaterialPage {
            task_id: task.as_str().into(),
            run_id: run.into(),
            revision: domain_run.dispatched_revision.get(),
            adopted_revision: domain_run.revision_for_progress().get(),
            input_groups,
            input_groups_total,
            input_groups_next_before,
            outputs,
            outputs_total,
            outputs_next_after,
        };
        // Large escaped identifiers can make transport bytes exceed raw JSON
        // estimates. Keep explicit cursors when reducing either sequence.
        while !fits_mcp(&result)? && result.outputs.len() > 1 {
            result.outputs.pop();
            result.outputs_next_after = Some(output_cursor(
                task.as_str(),
                run,
                result.outputs.last().expect("one output remains"),
            )?);
        }
        while !fits_mcp(&result)? && result.input_groups.len() > 1 {
            result.input_groups.pop();
            result.input_groups_next_before =
                result.input_groups.last().map(|group| group.revision);
        }
        if !fits_mcp(&result)? {
            return Err(E::CorruptStore);
        }
        transaction.commit()?;
        Ok(result)
    }

    pub(crate) fn run_material_count(&self, task: &TaskId, run: &str) -> Result<u64, E> {
        let transaction = self.connection.unchecked_transaction()?;
        let view = load(&transaction, &self.project, task.as_str())?;
        if !view
            .task
            .runs()
            .iter()
            .any(|value| value.id.as_str() == run)
        {
            return Err(E::NotFound);
        }
        let count = output_count(&transaction, task.as_str(), run)?;
        transaction.commit()?;
        Ok(count)
    }
}
