//! Optional service-wide admission settings. The same pool is handed to
//! every conversation before it can start a native process.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use axum::{Json, Router, extract::State, routing::get};
use prismlab_collaboration::{ConcurrencyLimits, SharedAdmissionPool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u64,
    limits: ConcurrencyLimits,
    #[serde(default)]
    commands: BTreeMap<String, Update>,
}

pub(crate) struct Settings {
    path: PathBuf,
    saved: Mutex<Saved>,
    pub(crate) pool: SharedAdmissionPool,
}

impl Settings {
    pub(crate) fn open(root: &Path) -> Result<Arc<Self>, ApiError> {
        let path = root.join("concurrency.json");
        let saved: Saved = match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() && crate::server::single_link(&path) => {
                if metadata.len() > 1024 * 1024 {
                    return Err(ApiError::storage());
                }
                serde_json::from_slice(&fs::read(&path).map_err(|_| ApiError::storage())?)
                    .map_err(|_| ApiError::storage())?
            }
            Ok(_) => return Err(ApiError::storage()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(_) => return Err(ApiError::storage()),
        };
        saved.limits.validate()?;
        let pool = SharedAdmissionPool::default();
        pool.set_limits(saved.limits.clone())?;
        Ok(Arc::new(Self {
            path,
            saved: Mutex::new(saved),
            pool,
        }))
    }

    fn snapshot(&self) -> Result<Value, ApiError> {
        let saved = self.saved.lock().map_err(|_| ApiError::storage())?;
        Ok(json!({"version":saved.version.to_string(),"usage":self.pool.snapshot()?}))
    }

    fn update(&self, request: Update) -> Result<Value, ApiError> {
        crate::dto::identity(&request.command_id)?;
        let expected = crate::dto::decimal(&request.expected_version)?;
        request.limits.validate()?;
        let mut saved = self.saved.lock().map_err(|_| ApiError::storage())?;
        if let Some(previous) = saved.commands.get(&request.command_id) {
            if previous != &request {
                return Err(prismlab_collaboration::CollaborationError::IdempotencyConflict.into());
            }
            return Ok(json!({"version":saved.version.to_string(),"usage":self.pool.snapshot()?}));
        }
        if saved.version != expected {
            return Err(prismlab_collaboration::CollaborationError::VersionConflict.into());
        }
        let mut next = saved.clone();
        next.version = next.version.checked_add(1).ok_or_else(ApiError::storage)?;
        next.limits = request.limits.clone();
        next.commands.insert(request.command_id.clone(), request);
        if serde_json::to_vec(&next)
            .map_err(|_| ApiError::storage())?
            .len()
            > 1024 * 1024
        {
            return Err(ApiError::storage());
        }
        crate::service::atomic_json(&self.path, &next)?;
        // Persist before publishing. Existing native processes keep their
        // reservations; lower limits govern only subsequent admission.
        *saved = next;
        self.pool.set_limits(saved.limits.clone())?;
        Ok(json!({"version":saved.version.to_string(),"usage":self.pool.snapshot()?}))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    command_id: String,
    expected_version: String,
    limits: ConcurrencyLimits,
}

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new().route("/api/v1/service/concurrency", get(snapshot).put(update))
}

async fn snapshot(State(manager): State<Arc<Projects>>) -> Result<Json<Value>, ApiError> {
    manager.concurrency.snapshot().map(Json)
}

async fn update(
    State(manager): State<Arc<Projects>>,
    Json(request): Json<Update>,
) -> Result<Json<Value>, ApiError> {
    let settings = manager.concurrency.clone();
    tokio::task::spawn_blocking(move || settings.update(request).map(Json))
        .await
        .map_err(|_| ApiError::storage())?
}
