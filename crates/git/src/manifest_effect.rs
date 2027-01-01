//! Guarded, atomic manifest file replacement with rollback of unchanged tool writes.

use crate::CancellationToken;
use arlott_application::execution::{
    EffectDraft, EffectError, EffectIntent, EffectObservation, ExecutionPlan, ExecutionStep,
    LocalEffects,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug)]
pub struct ManifestWrite {
    pub step_id: String,
    pub path: PathBuf,
    pub display: String,
    pub expected_before: Vec<u8>,
    pub intended_after: Vec<u8>,
    pub expected_hash: String,
    pub intended_hash: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Rollback {
    pub restored: Vec<String>,
    pub preserved: Vec<String>,
}

pub fn digest(bytes: &[u8]) -> String {
    let bytes = Sha256::digest(bytes);
    let mut digest = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(&mut digest, "{byte:02x}");
    }
    digest
}

fn file_digest(path: &Path) -> Result<Option<String>, EffectError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(EffectError::Unavailable),
    };
    if !metadata.file_type().is_file() {
        return Ok(None);
    }
    let bytes = fs::read(path).map_err(|_| EffectError::Unavailable)?;
    Ok(Some(digest(&bytes)))
}

fn stage(path: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile, EffectError> {
    let parent = path.parent().ok_or(EffectError::Failed)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".arlott-manifest-")
        .tempfile_in(parent)
        .map_err(|_| EffectError::Failed)?;
    temporary
        .write_all(bytes)
        .map_err(|_| EffectError::Failed)?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|_| EffectError::Failed)?;
    if let Ok(metadata) = fs::metadata(path) {
        temporary
            .as_file()
            .set_permissions(metadata.permissions())
            .map_err(|_| EffectError::Failed)?;
    }
    Ok(temporary)
}

#[derive(Clone)]
pub struct ManifestEffects {
    writes: Arc<BTreeMap<String, ManifestWrite>>,
    applied: Arc<Mutex<Vec<String>>>,
    cancel: CancellationToken,
}

pub struct EffectHandles {
    writes: Arc<BTreeMap<String, ManifestWrite>>,
    applied: Arc<Mutex<Vec<String>>>,
}

impl ManifestEffects {
    pub fn new(writes: Vec<ManifestWrite>, cancel: CancellationToken) -> (Self, EffectHandles) {
        let writes = Arc::new(
            writes
                .into_iter()
                .map(|write| (write.step_id.clone(), write))
                .collect::<BTreeMap<_, _>>(),
        );
        let applied = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                writes: Arc::clone(&writes),
                applied: Arc::clone(&applied),
                cancel,
            },
            EffectHandles { writes, applied },
        )
    }
}

impl EffectHandles {
    pub fn rollback(&self) -> Rollback {
        let applied = self
            .applied
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        rollback(&self.writes, &applied)
    }
}

impl LocalEffects for ManifestEffects {
    fn prepare(
        &mut self,
        _plan: &ExecutionPlan,
        step: &ExecutionStep,
    ) -> Result<EffectDraft, EffectError> {
        let write = self.writes.get(&step.id).ok_or(EffectError::Unavailable)?;
        Ok(EffectDraft {
            target: write.path.to_string_lossy().into_owned(),
            expected_before: Some(write.expected_hash.clone()),
            intended_after: Some(write.intended_hash.clone()),
        })
    }

    fn observe(&mut self, intent: &EffectIntent) -> Result<EffectObservation, EffectError> {
        if self.cancel.is_cancelled() {
            return Err(EffectError::Cancelled);
        }
        let write = self
            .writes
            .get(&intent.step_id)
            .ok_or(EffectError::Unavailable)?;
        if intent.target != write.path.to_string_lossy()
            || intent.expected_before.as_deref() != Some(write.expected_hash.as_str())
            || intent.intended_after.as_deref() != Some(write.intended_hash.as_str())
        {
            return Ok(EffectObservation::Conflict {
                evidence: "intent:changed".to_owned(),
            });
        }
        let current = file_digest(Path::new(&intent.target))?;
        match current {
            Some(current) if intent.intended_after.as_deref() == Some(current.as_str()) => {
                self.record(&intent.step_id);
                Ok(EffectObservation::Applied {
                    evidence: format!("applied:{current}"),
                })
            }
            Some(current) if intent.expected_before.as_deref() == Some(current.as_str()) => {
                Ok(EffectObservation::Absent)
            }
            Some(current) => Ok(EffectObservation::Conflict {
                evidence: format!("current:{current}"),
            }),
            None => Ok(EffectObservation::Conflict {
                evidence: "current:absent".to_owned(),
            }),
        }
    }

    fn apply(&mut self, intent: &EffectIntent) -> Result<String, EffectError> {
        if self.cancel.is_cancelled() {
            return Err(EffectError::Cancelled);
        }
        let write = self
            .writes
            .get(&intent.step_id)
            .ok_or(EffectError::Unavailable)?;
        if intent.target != write.path.to_string_lossy()
            || intent.expected_before.as_deref() != Some(write.expected_hash.as_str())
            || intent.intended_after.as_deref() != Some(write.intended_hash.as_str())
            || digest(&write.expected_before) != write.expected_hash
            || digest(&write.intended_after) != write.intended_hash
        {
            return Err(EffectError::Conflict);
        }
        if file_digest(&write.path)?.as_deref() != Some(write.expected_hash.as_str()) {
            return Err(EffectError::Conflict);
        }
        let temporary = stage(&write.path, &write.intended_after)?;
        if file_digest(&write.path)?.as_deref() != Some(write.expected_hash.as_str()) {
            return Err(EffectError::Conflict);
        }
        temporary
            .persist(&write.path)
            .map_err(|error| error.error)
            .map_err(|_| EffectError::Failed)?;
        let observed = file_digest(&write.path)?;
        if observed.as_deref() != Some(write.intended_hash.as_str()) {
            return Err(EffectError::Unconfirmed);
        }
        self.record(&intent.step_id);
        Ok(format!("applied:{}", write.intended_hash))
    }
}

impl ManifestEffects {
    fn record(&self, step_id: &str) {
        let mut applied = self
            .applied
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !applied.iter().any(|applied| applied == step_id) {
            applied.push(step_id.to_owned());
        }
    }

    /// Include files already recorded as applied in an earlier attempt so a
    /// later failure in the same operation can still restore them.
    pub fn seed_applied(&self, step_ids: impl IntoIterator<Item = String>) {
        let mut applied = self
            .applied
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for step_id in step_ids {
            if !applied.iter().any(|applied| applied == &step_id) {
                applied.push(step_id);
            }
        }
    }
}

/// Restore applied files only while they still match the exact tool-written bytes.
pub fn rollback(writes: &BTreeMap<String, ManifestWrite>, applied: &[String]) -> Rollback {
    let mut result = Rollback::default();
    for step_id in applied.iter().rev() {
        let Some(write) = writes.get(step_id) else {
            continue;
        };
        if file_digest(&write.path).ok().flatten().as_deref() != Some(write.intended_hash.as_str())
        {
            result.preserved.push(write.display.clone());
            continue;
        }
        let restored = (|| -> Result<bool, EffectError> {
            let temporary = stage(&write.path, &write.expected_before)?;
            if file_digest(&write.path)?.as_deref() != Some(write.intended_hash.as_str()) {
                return Ok(false);
            }
            temporary
                .persist(&write.path)
                .map_err(|error| error.error)
                .map_err(|_| EffectError::Failed)?;
            Ok(file_digest(&write.path).ok().flatten().as_deref()
                == Some(write.expected_hash.as_str()))
        })()
        .unwrap_or(false);
        if restored {
            result.restored.push(write.display.clone());
        } else {
            result.preserved.push(write.display.clone());
        }
    }
    result
}
