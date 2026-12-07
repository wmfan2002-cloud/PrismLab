//! Bounded material indexes for task navigation and one Run's evidence.
//! Full records remain available through `Application::material`.

use prismlab_domain::{RunId, TaskId};
use serde::{Deserialize, Serialize};

use crate::{Application, ApplicationError as E, MaterialInputGroup, Policy};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialIndexContent {
    pub preview: String,
    pub media_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialIndex {
    pub material_id: String,
    pub version: String,
    pub latest_version: String,
    pub title: String,
    pub category: String,
    pub kind: String,
    pub created_at_ms: String,
    pub has_origin: bool,
    pub content: MaterialIndexContent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunMaterialIndex {
    pub run_id: String,
    pub revision: u32,
    pub adopted_revision: u32,
    pub input_groups_total: u64,
    /// Registered material versions, separate from submission artifact strings.
    pub outputs_total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMaterialPage {
    pub task_id: String,
    pub task_version: String,
    pub revision: u32,
    pub version: String,
    pub inputs: Vec<MaterialIndex>,
    pub editable: bool,
    pub edit_blocker: Option<String>,
    pub runs: Vec<RunMaterialIndex>,
    pub runs_total: u64,
    pub runs_next_after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunMaterialPage {
    pub task_id: String,
    pub run_id: String,
    /// The Run's initial dispatched requirement revision; input groups retain
    /// later revisions without replacing this provenance.
    pub revision: u32,
    pub adopted_revision: u32,
    pub input_groups: Vec<MaterialInputGroup>,
    pub input_groups_total: u64,
    pub input_groups_next_before: Option<u32>,
    pub outputs: Vec<MaterialIndex>,
    pub outputs_total: u64,
    pub outputs_next_after: Option<String>,
}

fn limit(value: u16, maximum: u16) -> Result<(), E> {
    if (1..=maximum).contains(&value) {
        Ok(())
    } else {
        Err(E::InvalidInput)
    }
}

impl<P: Policy> Application<P> {
    /// Current requirement inputs and newest-first Run indexes. A continuation
    /// cursor is the last returned Run ID, not a numeric offset.
    pub fn task_material_page(
        &self,
        task: &TaskId,
        after: Option<&str>,
        page_limit: u16,
    ) -> Result<TaskMaterialPage, E> {
        limit(page_limit, 100)?;
        if let Some(after) = after {
            RunId::new(after)?;
        }
        self.database.task_material_page(task, after, page_limit)
    }

    /// Reads one exact Run. Each independent sequence has its own cursor;
    /// fewer than the requested count may fit the byte budget. Continue until
    /// the corresponding cursor is `None`.
    #[allow(clippy::too_many_arguments)]
    pub fn run_material_page(
        &self,
        task: &TaskId,
        run: &str,
        input_before: Option<u32>,
        input_limit: u16,
        outputs_after: Option<&str>,
        outputs_limit: u16,
    ) -> Result<RunMaterialPage, E> {
        RunId::new(run)?;
        limit(input_limit, 20)?;
        limit(outputs_limit, 100)?;
        if input_before == Some(0)
            || outputs_after.is_some_and(|value| value.is_empty() || value.len() > 8192)
        {
            return Err(E::InvalidInput);
        }
        self.database.run_material_page(
            task,
            run,
            input_before,
            input_limit,
            outputs_after,
            outputs_limit,
        )
    }

    /// Count registered output versions for one recorded Run without loading
    /// material bodies or treating legacy submission references as materials.
    pub fn run_material_count(&self, task: &TaskId, run: &str) -> Result<u64, E> {
        RunId::new(run)?;
        self.database.run_material_count(task, run)
    }
}
