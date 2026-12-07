use super::*;
use crate::materials::{StoredMaterial, material_inputs_editable, material_version};
use crate::{
    MaterialInput, MaterialInputGroup, MaterialRef, MaterialView, RunMaterials, TaskMaterials,
};

pub(super) const MATERIAL_SCHEMA: &str = "
CREATE TABLE materials(id TEXT PRIMARY KEY,version INTEGER NOT NULL CHECK(version>0));
CREATE TABLE material_versions(material_id TEXT NOT NULL REFERENCES materials(id),version INTEGER NOT NULL CHECK(version>0),record TEXT NOT NULL,task_id TEXT,run_id TEXT,PRIMARY KEY(material_id,version));
CREATE INDEX material_run_outputs ON material_versions(task_id,run_id);
CREATE TABLE material_commands(id TEXT PRIMARY KEY,request TEXT NOT NULL,result TEXT NOT NULL);
CREATE TABLE task_material_inputs(task_id TEXT NOT NULL REFERENCES tasks(id),revision INTEGER NOT NULL,version INTEGER NOT NULL,refs TEXT NOT NULL,PRIMARY KEY(task_id,revision));
CREATE TABLE run_material_inputs(task_id TEXT NOT NULL REFERENCES tasks(id),run_id TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(task_id,run_id));
";

pub(super) const MATERIAL_GROUP_SCHEMA: &str = "
CREATE TABLE run_material_input_groups(task_id TEXT NOT NULL REFERENCES tasks(id),run_id TEXT NOT NULL,revision INTEGER NOT NULL CHECK(revision>0),record TEXT NOT NULL,PRIMARY KEY(task_id,run_id,revision));
";

pub(super) const MATERIAL_GROUP_UPGRADE: &str = "
INSERT INTO run_material_input_groups(task_id,run_id,revision,record)
SELECT task_id,run_id,json_extract(record,'$.revision'),
json_object('revision',json_extract(record,'$.revision'),'selection_version',NULL,
'inputs',json_extract(record,'$.inputs'),'delivered_turn_id',json_extract(record,'$.inputs[0].delivered_turn_id'),'revision_adopted',json('false'))
FROM run_material_inputs;
";

fn input_group(
    connection: &Connection,
    task: &str,
    run: &str,
    revision: u32,
) -> Result<Option<MaterialInputGroup>, ApplicationError> {
    let record: Option<String> = connection.query_row(
        "SELECT record FROM run_material_input_groups WHERE task_id=?1 AND run_id=?2 AND revision=?3",
        params![task,run,revision], |row| row.get(0),
    ).optional()?;
    record.map(|record| decode(&record)).transpose()
}

fn material(
    connection: &Connection,
    id: &str,
    version: Option<&str>,
) -> Result<StoredMaterial, ApplicationError> {
    let latest: u64 = connection
        .query_row("SELECT version FROM materials WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or(ApplicationError::NotFound)?;
    let requested = version.map(material_version).transpose()?.unwrap_or(latest);
    let record: String = connection
        .query_row(
            "SELECT record FROM material_versions WHERE material_id=?1 AND version=?2",
            params![id, requested],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(ApplicationError::NotFound)?;
    let mut stored: StoredMaterial = decode(&record)?;
    if stored.captured_digest.is_some() && stored.view.kind != "workspace_file" {
        return Err(ApplicationError::CorruptStore);
    }
    stored.view.latest_version = latest.to_string();
    Ok(stored)
}

fn replay<T: DeserializeOwned>(
    connection: &Connection,
    id: &str,
    request: &str,
) -> Result<Option<T>, ApplicationError> {
    let row: Option<(String, String)> = connection
        .query_row(
            "SELECT request,result FROM material_commands WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(saved, result)| {
        if saved == request {
            decode(&result)
        } else {
            Err(ApplicationError::IdempotencyConflict)
        }
    })
    .transpose()
}

fn task_inputs(
    connection: &Connection,
    task: &str,
    revision: u32,
) -> Result<(u64, Vec<MaterialRef>), ApplicationError> {
    let row: Option<(u64, String)> = connection
        .query_row(
            "SELECT version,refs FROM task_material_inputs WHERE task_id=?1 AND revision=?2",
            params![task, revision],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(v, s)| Ok((v, decode(&s)?)))
        .unwrap_or(Ok((0, vec![])))
}

fn run_materials(
    connection: &Connection,
    project: &ProjectId,
    task: &str,
    run: &str,
) -> Result<RunMaterials, ApplicationError> {
    let task_view = load(connection, project, task)?;
    let domain_run = task_view
        .task
        .runs()
        .iter()
        .find(|r| r.id.as_str() == run)
        .ok_or(ApplicationError::NotFound)?;
    let saved: Option<String> = connection
        .query_row(
            "SELECT record FROM run_material_inputs WHERE task_id=?1 AND run_id=?2",
            params![task, run],
            |r| r.get(0),
        )
        .optional()?;
    let mut value: RunMaterials = saved
        .map(|s| decode(&s))
        .transpose()?
        .unwrap_or(RunMaterials {
            run_id: run.into(),
            revision: domain_run.dispatched_revision.get(),
            inputs: vec![],
            outputs: vec![],
        });
    if let Some(group) = input_group(connection, task, run, value.revision)? {
        value.inputs = group.inputs;
    }
    let mut query = connection.prepare("SELECT record FROM material_versions WHERE task_id=?1 AND run_id=?2 ORDER BY material_id,version")?;
    value.outputs = query
        .query_map(params![task, run], |r| r.get::<_, String>(0))?
        .map(|r| {
            let stored: StoredMaterial = decode(&r?)?;
            let mut view = material(
                connection,
                &stored.view.material_id,
                Some(&stored.view.version),
            )?
            .view;
            view.content.text = None;
            Ok(view)
        })
        .collect::<Result<Vec<_>, ApplicationError>>()?;
    Ok(value)
}

fn task_materials(
    connection: &Connection,
    project: &ProjectId,
    task: &str,
) -> Result<TaskMaterials, ApplicationError> {
    let current = load(connection, project, task)?;
    let revision = current.task.current_revision().number.get();
    let (version, refs) = task_inputs(connection, task, revision)?;
    let editable = material_inputs_editable(&current.task);
    let inputs = refs
        .iter()
        .map(|reference| {
            let mut view =
                material(connection, &reference.material_id, Some(&reference.version))?.view;
            view.content.text = None;
            Ok(view)
        })
        .collect::<Result<_, ApplicationError>>()?;
    Ok(TaskMaterials {
        task_id: task.into(),
        task_version: current.version.to_string(),
        revision,
        version: version.to_string(),
        inputs,
        editable,
        edit_blocker: (!editable).then(|| {
            "当前要求的输入已冻结或任务状态不允许编辑；新要求获准执行前可选择其输入。".into()
        }),
        runs: current
            .task
            .runs()
            .iter()
            .map(|r| run_materials(connection, project, task, r.id.as_str()))
            .collect::<Result<_, _>>()?,
    })
}

impl Database {
    pub(crate) fn material_input_selection(
        &self,
        task: &str,
        revision: u32,
    ) -> Result<crate::MaterialSelectionExpectation, ApplicationError> {
        let view = load(&self.connection, &self.project, task)?;
        if !view
            .task
            .revisions()
            .iter()
            .any(|value| value.number.get() == revision)
        {
            return Err(ApplicationError::NotFound);
        }
        let (version, inputs) = task_inputs(&self.connection, task, revision)?;
        Ok(crate::MaterialSelectionExpectation {
            revision,
            version: version.to_string(),
            inputs,
        })
    }
    pub(crate) fn material_input_group(
        &self,
        task: &str,
        run: &str,
        revision: u32,
    ) -> Result<Option<MaterialInputGroup>, ApplicationError> {
        let task_view = load(&self.connection, &self.project, task)?;
        let run_record = task_view
            .task
            .runs()
            .iter()
            .find(|value| value.id.as_str() == run)
            .ok_or(ApplicationError::NotFound)?;
        let mut group = input_group(&self.connection, task, run, revision)?;
        if let Some(group) = &mut group {
            group.revision_adopted = run_record
                .adopted_revisions
                .iter()
                .any(|value| value.get() == revision);
        }
        Ok(group)
    }
    pub(crate) fn frozen_material_inputs(
        &self,
        task: &str,
        run: &str,
    ) -> Result<Vec<MaterialInput>, ApplicationError> {
        let view = load(&self.connection, &self.project, task)?;
        if !view
            .task
            .runs()
            .iter()
            .any(|value| value.id.as_str() == run)
        {
            return Err(ApplicationError::NotFound);
        }
        let revision = view
            .task
            .runs()
            .iter()
            .find(|value| value.id.as_str() == run)
            .ok_or(ApplicationError::NotFound)?
            .dispatched_revision
            .get();
        Ok(input_group(&self.connection, task, run, revision)?
            .map_or_else(Vec::new, |value| value.inputs))
    }
    pub(crate) fn materials(&self) -> Result<Vec<MaterialView>, ApplicationError> {
        let mut query = self
            .connection
            .prepare("SELECT id FROM materials ORDER BY id")?;
        query
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|r| {
                let mut view = material(&self.connection, &r?, None)?.view;
                view.content.text = None;
                Ok(view)
            })
            .collect()
    }
    pub(crate) fn material(
        &self,
        id: &str,
        version: Option<&str>,
    ) -> Result<StoredMaterial, ApplicationError> {
        material(&self.connection, id, version)
    }
    pub(crate) fn material_versions(
        &self,
        id: &str,
    ) -> Result<Vec<MaterialView>, ApplicationError> {
        material(&self.connection, id, None)?;
        let mut query = self.connection.prepare(
            "SELECT version FROM material_versions WHERE material_id=?1 ORDER BY version DESC",
        )?;
        query
            .query_map([id], |r| r.get::<_, u64>(0))?
            .map(|r| Ok(material(&self.connection, id, Some(&r?.to_string()))?.view))
            .collect()
    }
    pub(crate) fn material_replay<T: DeserializeOwned>(
        &self,
        id: &str,
        request: &str,
    ) -> Result<Option<T>, ApplicationError> {
        replay(&self.connection, id, request)
    }
    pub(crate) fn task_materials(&self, task: &str) -> Result<TaskMaterials, ApplicationError> {
        task_materials(&self.connection, &self.project, task)
    }
}

impl StoreTransaction<'_> {
    pub(crate) fn material_input_group(
        &self,
        task: &str,
        run: &str,
        revision: u32,
    ) -> Result<Option<MaterialInputGroup>, ApplicationError> {
        input_group(&self.inner, task, run, revision)
    }
    pub(crate) fn material(
        &self,
        id: &str,
        version: Option<&str>,
    ) -> Result<StoredMaterial, ApplicationError> {
        material(&self.inner, id, version)
    }
    pub(crate) fn material_optional(
        &self,
        id: &str,
    ) -> Result<Option<StoredMaterial>, ApplicationError> {
        match material(&self.inner, id, None) {
            Ok(v) => Ok(Some(v)),
            Err(ApplicationError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub(crate) fn material_replay<T: DeserializeOwned>(
        &self,
        id: &str,
        request: &str,
    ) -> Result<Option<T>, ApplicationError> {
        replay(&self.inner, id, request)
    }
    pub(crate) fn material_finish<T: Serialize>(
        &self,
        id: &str,
        request: &str,
        result: &T,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO material_commands(id,request,result) VALUES(?1,?2,?3)",
            params![id, request, encode(result)?],
        )?;
        Ok(())
    }
    pub(crate) fn save_material(&self, value: &StoredMaterial) -> Result<(), ApplicationError> {
        let v = &value.view;
        let version = material_version(&v.version)?;
        self.inner.execute("INSERT INTO materials(id,version) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET version=excluded.version",params![v.material_id,version])?;
        self.inner.execute("INSERT INTO material_versions(material_id,version,record,task_id,run_id) VALUES(?1,?2,?3,?4,?5)",params![v.material_id,version,encode(value)?,v.origin.as_ref().map(|o|o.task_id.as_str()),v.origin.as_ref().and_then(|o|o.run_id.as_deref())])?;
        Ok(())
    }
    pub(crate) fn task_material_inputs(
        &self,
        task: &str,
        revision: u32,
    ) -> Result<(u64, Vec<MaterialRef>), ApplicationError> {
        task_inputs(&self.inner, task, revision)
    }
    pub(crate) fn save_task_material_inputs(
        &self,
        task: &str,
        revision: u32,
        version: u64,
        refs: &[MaterialRef],
    ) -> Result<(), ApplicationError> {
        self.inner.execute("INSERT INTO task_material_inputs(task_id,revision,version,refs) VALUES(?1,?2,?3,?4) ON CONFLICT(task_id,revision) DO UPDATE SET version=excluded.version,refs=excluded.refs",params![task,revision,version,encode(&refs)?])?;
        Ok(())
    }
    pub(crate) fn task_materials(&self, task: &str) -> Result<TaskMaterials, ApplicationError> {
        task_materials(&self.inner, self.project, task)
    }
    pub(crate) fn run_materials(
        &self,
        task: &str,
        run: &str,
    ) -> Result<RunMaterials, ApplicationError> {
        run_materials(&self.inner, self.project, task, run)
    }
    pub(crate) fn freeze_material_inputs(
        &self,
        task: &Task,
        previous_runs: &[String],
    ) -> Result<(), ApplicationError> {
        for run in task.runs() {
            if previous_runs.iter().any(|id| id == run.id.as_str()) {
                continue;
            }
            let exists: bool = self.inner.query_row(
                "SELECT EXISTS(SELECT 1 FROM run_material_inputs WHERE task_id=?1 AND run_id=?2)",
                params![task.id().as_str(), run.id.as_str()],
                |r| r.get(0),
            )?;
            if exists {
                continue;
            }
            let (_, refs) = task_inputs(
                &self.inner,
                task.id().as_str(),
                run.dispatched_revision.get(),
            )?;
            let inputs = refs
                .into_iter()
                .map(|r| {
                    let m = material(&self.inner, &r.material_id, Some(&r.version))?.view;
                    Ok(MaterialInput {
                        material_id: r.material_id,
                        version: r.version,
                        title: m.title,
                        kind: m.kind,
                        delivered_turn_id: None,
                        adopted_turn_id: None,
                    })
                })
                .collect::<Result<Vec<_>, ApplicationError>>()?;
            self.inner.execute(
                "INSERT INTO run_material_inputs(task_id,run_id,record) VALUES(?1,?2,?3)",
                params![
                    task.id().as_str(),
                    run.id.as_str(),
                    encode(&RunMaterials {
                        run_id: run.id.as_str().into(),
                        revision: run.dispatched_revision.get(),
                        inputs,
                        outputs: vec![]
                    })?
                ],
            )?;
            self.freeze_material_revision_inputs(
                task,
                run.id.as_str(),
                run.dispatched_revision.get(),
            )?;
        }
        Ok(())
    }
    pub(crate) fn freeze_material_revision_inputs(
        &self,
        task: &Task,
        run: &str,
        revision: u32,
    ) -> Result<(), ApplicationError> {
        if input_group(&self.inner, task.id().as_str(), run, revision)?.is_some() {
            return Ok(());
        }
        let (version, refs) = task_inputs(&self.inner, task.id().as_str(), revision)?;
        let inputs = refs
            .into_iter()
            .map(|reference| {
                let material = material(
                    &self.inner,
                    &reference.material_id,
                    Some(&reference.version),
                )?
                .view;
                Ok(MaterialInput {
                    material_id: reference.material_id,
                    version: reference.version,
                    title: material.title,
                    kind: material.kind,
                    delivered_turn_id: None,
                    adopted_turn_id: None,
                })
            })
            .collect::<Result<_, ApplicationError>>()?;
        let group = MaterialInputGroup {
            revision,
            selection_version: Some(version.to_string()),
            inputs,
            delivered_turn_id: None,
            revision_adopted: false,
        };
        self.inner.execute("INSERT INTO run_material_input_groups(task_id,run_id,revision,record) VALUES(?1,?2,?3,?4)",
            params![task.id().as_str(),run,revision,encode(&group)?])?;
        Ok(())
    }
    pub(crate) fn mark_material_inputs(
        &self,
        task: &str,
        run: &str,
        turn: &str,
        adopt: Option<&[MaterialRef]>,
    ) -> Result<(), ApplicationError> {
        let view = self.task(task)?;
        let revision = view
            .task
            .runs()
            .iter()
            .find(|value| value.id.as_str() == run)
            .ok_or(ApplicationError::NotFound)?
            .dispatched_revision
            .get();
        self.mark_revision_material_inputs(task, run, revision, turn, adopt)
    }
    pub(crate) fn mark_revision_material_inputs(
        &self,
        task: &str,
        run: &str,
        revision: u32,
        turn: &str,
        adopt: Option<&[MaterialRef]>,
    ) -> Result<(), ApplicationError> {
        let Some(mut value) = input_group(&self.inner, task, run, revision)? else {
            return if adopt.is_some_and(|refs| !refs.is_empty()) {
                Err(ApplicationError::Forbidden)
            } else {
                Ok(())
            };
        };
        if let Some(refs) = adopt
            && refs.iter().any(|r| {
                !value.inputs.iter().any(|i| {
                    i.material_id == r.material_id
                        && i.version == r.version
                        && i.delivered_turn_id.is_some()
                })
            })
        {
            return Err(ApplicationError::Forbidden);
        }
        for input in &mut value.inputs {
            match adopt {
                None => {
                    if input.delivered_turn_id.is_none() {
                        input.delivered_turn_id = Some(turn.into());
                    }
                }
                Some(refs)
                    if refs.iter().any(|r| {
                        r.material_id == input.material_id && r.version == input.version
                    }) =>
                {
                    if input.adopted_turn_id.is_none() {
                        input.adopted_turn_id = Some(turn.into());
                    }
                }
                _ => {}
            }
        }
        if adopt.is_none() && value.delivered_turn_id.is_none() {
            value.delivered_turn_id = Some(turn.into());
        }
        self.inner.execute("UPDATE run_material_input_groups SET record=?1 WHERE task_id=?2 AND run_id=?3 AND revision=?4",params![encode(&value)?,task,run,revision])?;
        Ok(())
    }
}
