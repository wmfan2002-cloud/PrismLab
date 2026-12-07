use super::*;

fn never_started(connection: &Connection, task: &str, run: &str) -> Result<bool, ApplicationError> {
    // Prepared attempts also block: a crash between preparation and native
    // startup must not be disguised as an untouched queued Run.
    let evidence: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_records s,json_each(s.record,'$.attempts') a WHERE json_extract(a.value,'$.run_binding.task')=?1 AND json_extract(a.value,'$.run_binding.run')=?2)
        OR EXISTS(SELECT 1 FROM run_turn_admissions WHERE task_id=?1 AND run_id=?2)
        OR EXISTS(SELECT 1 FROM outbox o WHERE o.task_id=?1 AND json_extract(o.message,'$.run')=?2 AND o.state NOT IN ('queued','claimed'))
        OR EXISTS(SELECT 1 FROM delivery_attempts a JOIN outbox o ON o.id=a.message_id WHERE o.task_id=?1 AND json_extract(o.message,'$.run')=?2 AND a.state NOT IN ('claimed','expired_unattempted'))
        OR EXISTS(SELECT 1 FROM inbox WHERE task_id=?1 AND json_extract(fact,'$.run_id')=?2)",
        params![task, run], |row| row.get(0),
    )?;
    Ok(!evidence)
}

impl Database {
    pub(crate) fn run_never_started(
        &self,
        task: &str,
        run: &str,
    ) -> Result<bool, ApplicationError> {
        never_started(&self.connection, task, run)
    }
}
impl StoreTransaction<'_> {
    pub(crate) fn run_never_started(
        &self,
        task: &str,
        run: &str,
    ) -> Result<bool, ApplicationError> {
        never_started(&self.inner, task, run)
    }
    pub(crate) fn handoff_task_ids(&self) -> Result<Vec<String>, ApplicationError> {
        let mut query = self.inner.prepare("SELECT id FROM tasks ORDER BY id")?;
        Ok(query
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn retire_unstarted_run_outbox(
        &self,
        task: &str,
        run: &str,
        at_ms: u64,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "UPDATE outbox SET retired='run_withdrawn',retired_at=?1 WHERE task_id=?2 AND json_extract(message,'$.run')=?3 AND kind='Execute' AND state IN ('queued','claimed') AND retired IS NULL",
            params![at_ms, task, run],
        )?;
        Ok(())
    }
}
