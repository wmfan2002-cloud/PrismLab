use super::*;
use crate::{FineRuleGrant, FineToolRules};

pub(super) const FINE_RULE_SCHEMA: &str = "
CREATE TABLE task_fine_rules(task_id TEXT NOT NULL REFERENCES tasks(id),revision INTEGER NOT NULL CHECK(revision>0),record TEXT NOT NULL,PRIMARY KEY(task_id,revision));
CREATE TABLE fine_rule_grants(task_id TEXT NOT NULL REFERENCES tasks(id),authorization TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(task_id,authorization));
";

fn rules(
    connection: &Connection,
    task: &str,
    revision: u32,
) -> Result<FineToolRules, ApplicationError> {
    let text: Option<String> = connection
        .query_row(
            "SELECT record FROM task_fine_rules WHERE task_id=?1 AND revision=?2",
            params![task, revision],
            |row| row.get(0),
        )
        .optional()?;
    let rules: FineToolRules = text
        .map(|text| decode(&text))
        .transpose()?
        .unwrap_or_default();
    rules
        .validate()
        .map_err(|_| ApplicationError::CorruptStore)?;
    Ok(rules)
}

fn grant(
    connection: &Connection,
    task: &str,
    authorization: &str,
) -> Result<Option<FineRuleGrant>, ApplicationError> {
    let text: Option<String> = connection
        .query_row(
            "SELECT record FROM fine_rule_grants WHERE task_id=?1 AND authorization=?2",
            params![task, authorization],
            |row| row.get(0),
        )
        .optional()?;
    text.map(|text| decode(&text)).transpose()
}

impl Database {
    pub(crate) fn task_fine_rules(
        &self,
        task: &str,
        revision: u32,
    ) -> Result<FineToolRules, ApplicationError> {
        rules(&self.connection, task, revision)
    }
    pub(crate) fn fine_rule_grant(
        &self,
        task: &str,
        authorization: &str,
    ) -> Result<Option<FineRuleGrant>, ApplicationError> {
        grant(&self.connection, task, authorization)
    }
}

impl StoreTransaction<'_> {
    pub(crate) fn task_fine_rules(
        &self,
        task: &str,
        revision: u32,
    ) -> Result<FineToolRules, ApplicationError> {
        rules(&self.inner, task, revision)
    }
    pub(crate) fn fine_rule_grant(
        &self,
        task: &str,
        authorization: &str,
    ) -> Result<Option<FineRuleGrant>, ApplicationError> {
        grant(&self.inner, task, authorization)
    }

    pub(crate) fn save_task_fine_rules(
        &self,
        task: &Task,
        command: &Command,
    ) -> Result<(), ApplicationError> {
        let requirements = match command {
            Command::Create { requirements, .. } | Command::Revise { requirements, .. } => {
                requirements
            }
            _ => return Ok(()),
        };
        let revision = task.current_revision().number.get();
        let rules = match &requirements.fine_rules {
            Some(rules) => rules.clone(),
            None if revision > 1 => self.task_fine_rules(task.id().as_str(), revision - 1)?,
            None => FineToolRules::AllAsk {},
        };
        rules.validate()?;
        self.inner.execute(
            "INSERT INTO task_fine_rules(task_id,revision,record) VALUES(?1,?2,?3)",
            params![task.id().as_str(), revision, encode(&rules)?],
        )?;
        Ok(())
    }

    pub(crate) fn save_fine_rule_grant(
        &self,
        task: &str,
        grant: &FineRuleGrant,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO fine_rule_grants(task_id,authorization,record) VALUES(?1,?2,?3)",
            params![task, grant.authorization_id, encode(grant)?],
        )?;
        Ok(())
    }
}
