//! Conversation identities belong to real Projects. A default conversation is
//! the existing Project controller, not a copied or reidentified Project.
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    CollaborationError as E, ProjectRegistration, ProjectRegistry, valid_id, valid_text,
};

pub const DEFAULT_CONVERSATION: &str = "default";

pub(crate) const REGISTRY_V3: &str = "
CREATE TABLE project_conversations(project TEXT NOT NULL REFERENCES project_catalog(id), id TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY(project,id));
CREATE TABLE conversation_commands(project TEXT NOT NULL, id TEXT NOT NULL, request TEXT NOT NULL, conversation TEXT NOT NULL, PRIMARY KEY(project,id), FOREIGN KEY(project,conversation) REFERENCES project_conversations(project,id));
CREATE TABLE published_materials(project TEXT NOT NULL REFERENCES project_catalog(id), id TEXT NOT NULL, source_conversation TEXT NOT NULL, material TEXT NOT NULL, version TEXT NOT NULL, record TEXT NOT NULL, snapshot TEXT, PRIMARY KEY(project,id), UNIQUE(project,source_conversation,material,version));
CREATE TABLE publication_commands(project TEXT NOT NULL, id TEXT NOT NULL, request TEXT NOT NULL, publication TEXT NOT NULL, PRIMARY KEY(project,id), FOREIGN KEY(project,publication) REFERENCES published_materials(project,id));
PRAGMA user_version=3;";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationRegistration {
    pub project_id: String,
    pub conversation_id: String,
    pub name: String,
}

impl ConversationRegistration {
    pub fn default_for(project: &ProjectRegistration) -> Self {
        Self {
            project_id: project.project_id.clone(),
            conversation_id: DEFAULT_CONVERSATION.into(),
            name: "主要对话".into(),
        }
    }
}

impl ProjectRegistry {
    /// The default is projected from the original Project registration, so a
    /// read of a closed legacy Project never opens or moves its databases.
    pub fn conversations(&self, project: &str) -> Result<Vec<ConversationRegistration>, E> {
        let registration = self.project(project)?;
        let mut default = ConversationRegistration::default_for(&registration);
        if let Some(name) = self
            .connection
            .query_row(
                "SELECT name FROM project_conversations WHERE project=?1 AND id=?2",
                params![project, DEFAULT_CONVERSATION],
                |row| row.get(0),
            )
            .optional()?
        {
            default.name = name;
        }
        let mut items = vec![default];
        let mut query = self.connection.prepare(
            "SELECT id,name FROM project_conversations WHERE project=?1 AND id<>?2 ORDER BY id",
        )?;
        for row in query.query_map(params![project, DEFAULT_CONVERSATION], |row| {
            Ok(ConversationRegistration {
                project_id: project.into(),
                conversation_id: row.get(0)?,
                name: row.get(1)?,
            })
        })? {
            items.push(row?);
        }
        Ok(items)
    }

    pub fn conversation(
        &self,
        project: &str,
        conversation: &str,
    ) -> Result<ConversationRegistration, E> {
        let registration = self.project(project)?;
        if conversation == DEFAULT_CONVERSATION {
            if let Some(name) = self
                .connection
                .query_row(
                    "SELECT name FROM project_conversations WHERE project=?1 AND id=?2",
                    params![project, DEFAULT_CONVERSATION],
                    |row| row.get(0),
                )
                .optional()?
            {
                return Ok(ConversationRegistration {
                    project_id: project.into(),
                    conversation_id: DEFAULT_CONVERSATION.into(),
                    name,
                });
            }
            return Ok(ConversationRegistration::default_for(&registration));
        }
        self.connection
            .query_row(
                "SELECT id,name FROM project_conversations WHERE project=?1 AND id=?2",
                params![project, conversation],
                |row| {
                    Ok(ConversationRegistration {
                        project_id: project.into(),
                        conversation_id: row.get(0)?,
                        name: row.get(1)?,
                    })
                },
            )
            .optional()?
            .ok_or(E::NotFound)
    }

    /// Gives a conversation another name. Only its metadata changes; a
    /// default-conversation override is stored separately from the Project.
    pub fn rename_conversation(
        &mut self,
        project: &str,
        conversation: &str,
        name: &str,
    ) -> Result<ConversationRegistration, E> {
        self.project(project)?;
        valid_text(name)?;
        if conversation == DEFAULT_CONVERSATION {
            self.connection.execute(
                "INSERT INTO project_conversations(project,id,name) VALUES(?1,?2,?3) ON CONFLICT(project,id) DO UPDATE SET name=excluded.name",
                params![project, DEFAULT_CONVERSATION, name],
            )?;
            return Ok(ConversationRegistration {
                project_id: project.into(),
                conversation_id: DEFAULT_CONVERSATION.into(),
                name: name.into(),
            });
        }
        let changed = self.connection.execute(
            "UPDATE project_conversations SET name=?3 WHERE project=?1 AND id=?2",
            params![project, conversation, name],
        )?;
        if changed == 0 {
            return Err(E::NotFound);
        }
        Ok(ConversationRegistration {
            project_id: project.into(),
            conversation_id: conversation.into(),
            name: name.into(),
        })
    }

    pub fn delete_conversation(&mut self, project: &str, conversation: &str) -> Result<bool, E> {
        self.project(project)?;
        if conversation == DEFAULT_CONVERSATION {
            return Err(E::InvalidInput);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM conversation_commands WHERE project=?1 AND conversation=?2",
            params![project, conversation],
        )?;
        let changed = tx.execute(
            "DELETE FROM project_conversations WHERE project=?1 AND id=?2",
            params![project, conversation],
        )?;
        if changed == 0 {
            return Err(E::NotFound);
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn clear_default_conversation_override(&mut self, project: &str) -> Result<(), E> {
        self.project(project)?;
        self.connection.execute(
            "DELETE FROM project_conversations WHERE project=?1 AND id=?2",
            params![project, DEFAULT_CONVERSATION],
        )?;
        Ok(())
    }

    /// Creates only metadata. No workspace ownership, runtime, or authority is
    /// acquired until the explicit open/configuration/authorization operations.
    pub fn create_conversation(
        &mut self,
        project: &str,
        command: &str,
        name: &str,
    ) -> Result<ConversationRegistration, E> {
        self.ensure_project_openable(project)?;
        valid_id(command)?;
        valid_text(name)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT request,conversation FROM conversation_commands WHERE project=?1 AND id=?2",
                params![project, command],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((request, conversation_id)) = existing {
            if request != name {
                return Err(E::IdempotencyConflict);
            }
            return Ok(ConversationRegistration {
                project_id: project.into(),
                conversation_id,
                name: name.into(),
            });
        }
        let conversation_id = crate::fresh_conversation_id()?;
        tx.execute(
            "INSERT INTO project_conversations(project,id,name) VALUES(?1,?2,?3)",
            params![project, conversation_id, name],
        )?;
        tx.execute("INSERT INTO conversation_commands(project,id,request,conversation) VALUES(?1,?2,?3,?4)", params![project, command, name, conversation_id])?;
        tx.commit()?;
        Ok(ConversationRegistration {
            project_id: project.into(),
            conversation_id,
            name: name.into(),
        })
    }
}
