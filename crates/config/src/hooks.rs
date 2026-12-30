use crate::{ConfigError, EffectiveConfig};
use arlott_application::hooks::{
    BuiltinHookTask, HookEvent, HookTask, HookTaskAccess, HookValidation,
};
use serde_json::Value;
use std::path::Path;

impl EffectiveConfig {
    /// Resolve the configured hook task graph for one Git event.
    pub fn hook_tasks(&self, event: HookEvent) -> Result<Vec<HookTask>, ConfigError> {
        let Some(tasks) = self.value()["hooks"][event.as_str()].as_array() else {
            return Ok(Vec::new());
        };
        tasks
            .iter()
            .enumerate()
            .map(|(index, task)| {
                let id = task["id"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("task-{}", index + 1));
                let builtin = task["builtin"]
                    .as_str()
                    .and_then(BuiltinHookTask::parse);
                let executable = task["executable"].as_str().map(str::to_owned);
                let access = match task["access"].as_str() {
                    Some(value) => HookTaskAccess::parse(value).unwrap_or_default(),
                    None if builtin.is_some() => HookTaskAccess::ReadOnly,
                    None => HookTaskAccess::Write,
                };
                Ok(HookTask {
                    id,
                    builtin,
                    executable,
                    args: strings(&task["args"]),
                    include: strings(&task["include"]),
                    exclude: strings(&task["exclude"]),
                    after: strings(&task["after"]),
                    timeout_seconds: task["timeoutSeconds"].as_u64(),
                    working_directory: task["workingDirectory"].as_str().map(str::to_owned),
                    access,
                })
            })
            .collect()
    }

    /// Build the validation context for built-in hook tasks.
    pub fn hook_validation(&self) -> Result<HookValidation, ConfigError> {
        let exceptions = crate::exceptions::parse(
            self.value(),
            &self.provenance,
            Path::new("arlott.yaml"),
        )?;
        Ok(HookValidation::new(
            self.commit_policy()?,
            self.branch_severity(),
            exceptions,
        ))
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
