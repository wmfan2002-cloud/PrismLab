//! Retire permanently undeliverable outbox rows without deleting history.

use crate::{CollaborationError as E, *};
use prismlab_application::MessageKind;
use prismlab_domain::TaskId;
use std::collections::BTreeMap;

impl ProjectController {
    pub(crate) fn retire_dead_deliveries(&mut self) -> Result<(), E> {
        let now = crate::materials::now_ms()?;
        if now < self.next_outbox_sweep {
            return Ok(());
        }
        self.next_outbox_sweep = now.saturating_add(1000);
        let credential = self.dispatcher_credential();
        self.application
            .recover_expired(&credential, now)
            .map_err(app_error)?;
        let mut tasks = BTreeMap::new();
        for kind in [
            MessageKind::Execute,
            MessageKind::AdoptRevision,
            MessageKind::Stop,
        ] {
            let mut after = None;
            loop {
                let page = self
                    .application
                    .queued_page(kind, None, after, 256)
                    .map_err(app_error)?;
                after = page.next_after;
                let mut dead = vec![];
                for record in page.items {
                    if !tasks.contains_key(&record.message.task) {
                        let task = self
                            .application
                            .task(&TaskId::new(&record.message.task).map_err(|_| E::CorruptStore)?)
                            .map_err(app_error)?
                            .task;
                        tasks.insert(record.message.task.clone(), task);
                    }
                    let task = tasks.get(&record.message.task).ok_or(E::CorruptStore)?;
                    let run = task
                        .runs()
                        .iter()
                        .find(|run| run.id.as_str() == record.message.run)
                        .ok_or(E::CorruptStore)?;
                    let stale_for_revision = kind != MessageKind::Stop
                        && (kind != MessageKind::Execute || run.started)
                        && record.message.revision < task.current_revision().number.get();
                    if !run.is_live() || stale_for_revision {
                        dead.push(record.id);
                    }
                }
                if !dead.is_empty() {
                    self.application
                        .retire_undeliverable(&credential, &dead, now)
                        .map_err(app_error)?;
                }
                if after.is_none() {
                    break;
                }
            }
        }
        Ok(())
    }
}
