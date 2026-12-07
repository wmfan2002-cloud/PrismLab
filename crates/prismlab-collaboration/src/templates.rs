//! Private, shared template catalog. Each version is immutable and carries no
//! Project-local instance identity, authorization or native session state.
use crate::{CollaborationError as E, app_error, valid_id, valid_text};
use prismlab_application::{PlanDefinition, TemplateRef, TemplateView, customization_version};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{fmt, path::Path, time::Duration};

pub struct TemplateStore {
    connection: Connection,
}
impl fmt::Debug for TemplateStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TemplateStore(<private>)")
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TemplateCommand {
    Create {
        template_id: String,
        definition: PlanDefinition,
        copied_from: Option<TemplateRef>,
    },
    Update {
        template_id: String,
        expected_version: String,
        definition: PlanDefinition,
    },
    Copy {
        template_id: String,
        expected_version: String,
        new_template_id: String,
        name: String,
    },
}
impl TemplateStore {
    pub fn open(path: &Path) -> Result<Self, E> {
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(E::InvalidInput);
        }
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_millis(200))?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let app: i64 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if version == 0 && app == 0 {
            let count: i64 = tx.query_row(
                "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
                [],
                |r| r.get(0),
            )?;
            if count != 0 {
                return Err(E::CorruptStore);
            }
            tx.execute_batch("CREATE TABLE templates(id TEXT NOT NULL,version INTEGER NOT NULL,record TEXT NOT NULL,PRIMARY KEY(id,version)); CREATE TABLE template_commands(id TEXT PRIMARY KEY,request TEXT NOT NULL,result TEXT NOT NULL);")?;
            tx.pragma_update(None, "application_id", 0x50525450_i64)?;
            tx.pragma_update(None, "user_version", 1)?;
            for template in builtin_templates() {
                save(&tx, &template)?;
            }
        } else if version != 1 || app != 0x50525450 {
            return Err(E::CorruptStore);
        }
        tx.commit()?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        Ok(Self { connection })
    }
    pub fn list(&self) -> Result<Vec<TemplateView>, E> {
        let mut query = self.connection.prepare("SELECT record FROM templates t WHERE version=(SELECT max(version) FROM templates WHERE id=t.id) ORDER BY id")?;
        query
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|row| serde_json::from_str(&row?).map_err(|_| E::CorruptStore))
            .collect()
    }
    pub fn get(&self, id: &str, version: Option<&str>) -> Result<TemplateView, E> {
        read(&self.connection, id, version)
    }
    pub fn execute(&mut self, id: &str, command: TemplateCommand) -> Result<TemplateView, E> {
        valid_id(id)?;
        let canonical = serde_json::to_string(&command).map_err(|_| E::InvalidInput)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: Option<(String, String)> = tx
            .query_row(
                "SELECT request,result FROM template_commands WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((request, result)) = old {
            if canonical != request {
                return Err(E::IdempotencyConflict);
            }
            return serde_json::from_str(&result).map_err(|_| E::CorruptStore);
        }
        let view = match command {
            TemplateCommand::Create {
                template_id,
                definition,
                copied_from,
            } => {
                if let Some(reference) = &copied_from {
                    read(&tx, &reference.template_id, Some(&reference.version))?;
                }
                ensure_new(&tx, &template_id)?;
                TemplateView {
                    template_id,
                    version: "1".into(),
                    builtin: false,
                    copied_from,
                    definition,
                }
            }
            TemplateCommand::Update {
                template_id,
                expected_version,
                definition,
            } => {
                let current = read(&tx, &template_id, None)?;
                if current.builtin {
                    return Err(E::Forbidden);
                }
                let version = customization_version(&expected_version).map_err(app_error)?;
                if current.version != expected_version {
                    return Err(E::VersionConflict);
                }
                TemplateView {
                    version: (version + 1).to_string(),
                    definition,
                    ..current
                }
            }
            TemplateCommand::Copy {
                template_id,
                expected_version,
                new_template_id,
                name,
            } => {
                valid_text(&name)?;
                ensure_new(&tx, &new_template_id)?;
                let mut current = read(&tx, &template_id, Some(&expected_version))?;
                current.definition.name = name;
                TemplateView {
                    template_id: new_template_id,
                    version: "1".into(),
                    builtin: false,
                    copied_from: Some(TemplateRef {
                        template_id,
                        version: expected_version,
                    }),
                    definition: current.definition,
                }
            }
        };
        view.definition.validate().map_err(app_error)?;
        save(&tx, &view)?;
        let result = serde_json::to_string(&view).map_err(|_| E::InvalidInput)?;
        tx.execute(
            "INSERT INTO template_commands(id,request,result) VALUES(?1,?2,?3)",
            params![id, canonical, result],
        )?;
        tx.commit()?;
        Ok(view)
    }
}
fn ensure_new(connection: &Connection, id: &str) -> Result<(), E> {
    valid_id(id)?;
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM templates WHERE id=?1)",
        [id],
        |r| r.get(0),
    )?;
    if exists {
        Err(E::VersionConflict)
    } else {
        Ok(())
    }
}
fn read(connection: &Connection, id: &str, version: Option<&str>) -> Result<TemplateView, E> {
    valid_id(id)?;
    let version = version
        .map(customization_version)
        .transpose()
        .map_err(app_error)?;
    let text: Option<String> = connection.query_row("SELECT record FROM templates WHERE id=?1 AND (?2 IS NULL OR version=?2) ORDER BY version DESC LIMIT 1",params![id,version],|r| r.get(0)).optional()?;
    serde_json::from_str(&text.ok_or(E::NotFound)?).map_err(|_| E::CorruptStore)
}
fn save(connection: &Connection, view: &TemplateView) -> Result<(), E> {
    connection.execute(
        "INSERT INTO templates(id,version,record) VALUES(?1,?2,?3)",
        params![
            view.template_id,
            customization_version(&view.version).map_err(app_error)?,
            serde_json::to_string(view).map_err(|_| E::InvalidInput)?
        ],
    )?;
    Ok(())
}

pub fn builtin_templates() -> Vec<TemplateView> {
    use prismlab_application::*;
    let role = RoleDefinition {
        role_id: "researcher".into(),
        label: "研究执行者".into(),
        instructions:
            "围绕任务问题收集可核对的证据，区分观察、解释与未知，记录已有产物和剩余工作。".into(),
    };
    let step = |id: &str, title: &str, goal: &str, deps: &[&str]| StepDefinition {
        step_id: id.into(),
        title: title.into(),
        role_id: role.role_id.clone(),
        requirements: Requirements {
            goal: goal.into(),
            work_scope: "当前 Project 已授权的材料与工作范围；执行前补全具体资源边界。".into(),
            deliverables: vec![format!("{title}的证据与结论")],
            acceptance_criteria: vec!["结果可追溯到来源或检查，说明限制与未解决问题。".into()],
            fine_rules: None,
        },
        depends_on: deps.iter().map(|s| (*s).into()).collect(),
        review_policy: ReviewPolicy::CoordinatorOrUser,
        execution: ExecutionIntent {
            model: ModelSelection::Inherit {},
            tools: ToolSelection::Inherit {},
            per_run_max_turns: None,
        },
    };
    vec![
        TemplateView {
            template_id: "builtin-idea-validation".into(),
            version: "1".into(),
            builtin: true,
            copied_from: None,
            definition: PlanDefinition {
                name: "idea 调研与最小验证".into(),
                description: "从问题与已有证据开始，自行调整步骤与依赖，再进行有界验证。".into(),
                roles: vec![role.clone()],
                steps: vec![
                    step(
                        "research",
                        "问题与已有工作",
                        "明确研究问题、已有工作和重要未知。",
                        &[],
                    ),
                    step(
                        "validate",
                        "最小验证",
                        "针对最有判别力的未知执行已授权的最小验证。",
                        &["research"],
                    ),
                ],
            },
        },
        TemplateView {
            template_id: "builtin-results-report".into(),
            version: "1".into(),
            builtin: true,
            copied_from: None,
            definition: PlanDefinition {
                name: "已有结果到分析报告".into(),
                description: "核对已有结果，形成有来源和适用条件的分析报告。".into(),
                roles: vec![role.clone()],
                steps: vec![
                    step(
                        "inspect",
                        "结果核对",
                        "核对已有结果、实验条件和数据质量。",
                        &[],
                    ),
                    step(
                        "report",
                        "分析报告",
                        "比较关键结果，解释证据并形成可使用的报告。",
                        &["inspect"],
                    ),
                ],
            },
        },
    ]
}
