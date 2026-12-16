//! Checks on a batch of new tasks that need nothing from the store.

use std::collections::HashMap;

use crate::credentials::sha256_hex;
use crate::ids::is_slug_char;
use crate::message::check_text_and_labels;
use crate::{ChannelPath, Label, Principal};

use super::{TaskError, TaskId, MAX_BATCH, MAX_DEPENDENCIES, MAX_TASK_KEY_CHARS};

/// A dependency of a new task: an existing task, or another task of the same batch by key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskRef {
    Id(TaskId),
    Key(String),
}

/// One task to create. The brief becomes the root message of a new thread in `channel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTaskSpec {
    /// Names the task inside its batch so other tasks of the batch can depend on it.
    pub key: Option<String>,
    pub channel: ChannelPath,
    pub text: String,
    pub labels: Vec<Label>,
    pub depends_on: Vec<TaskRef>,
    pub assignee: Option<Principal>,
}

/// Checks a batch: its size, each brief and its labels, the keys, the number of dependencies,
/// and that no task depends on itself or on a cycle within the batch. Whether an id names an
/// existing, unfinished task of the board is the store's check.
pub fn check_batch(specs: &[NewTaskSpec]) -> Result<(), TaskError> {
    if specs.is_empty() {
        return Err(TaskError::EmptyBatch);
    }
    if specs.len() > MAX_BATCH {
        return Err(TaskError::TooMany {
            what: "tasks in a batch",
            max: MAX_BATCH,
        });
    }
    let mut keys: HashMap<&str, usize> = HashMap::new();
    for (index, spec) in specs.iter().enumerate() {
        check_text_and_labels(&spec.text, &spec.labels)
            .map_err(|source| TaskError::Invalid { index, source })?;
        if let Some(key) = &spec.key {
            let len = key.chars().count();
            if !(1..=MAX_TASK_KEY_CHARS).contains(&len) || !key.chars().all(is_slug_char) {
                return Err(TaskError::BadKey { index });
            }
            if keys.insert(key, index).is_some() {
                return Err(TaskError::DuplicateKey { index });
            }
        }
    }
    // edges[i]: the batch tasks that task i depends on.
    let mut edges: Vec<Vec<usize>> = Vec::with_capacity(specs.len());
    for (index, spec) in specs.iter().enumerate() {
        if spec.depends_on.len() > MAX_DEPENDENCIES {
            return Err(TaskError::TooMany {
                what: "dependencies",
                max: MAX_DEPENDENCIES,
            });
        }
        for (i, dep) in spec.depends_on.iter().enumerate() {
            if spec.depends_on[..i].contains(dep) {
                return Err(TaskError::DuplicateDependency { index });
            }
        }
        let mut mine = Vec::new();
        for dep in &spec.depends_on {
            if let TaskRef::Key(key) = dep {
                let target = *keys
                    .get(key.as_str())
                    .ok_or(TaskError::UnknownKey { index })?;
                if target == index {
                    return Err(TaskError::SelfDependency { index });
                }
                mine.push(target);
            }
        }
        edges.push(mine);
    }
    if has_cycle(&edges) {
        return Err(TaskError::Cycle);
    }
    Ok(())
}

/// A fingerprint of a whole batch request, to tell a retried create from a different one under the
/// same idempotency key. Every field is length-prefixed, so no two different batches share the
/// encoding; the store keeps only the sha256 of it.
pub fn batch_fingerprint(specs: &[NewTaskSpec]) -> String {
    fn put(out: &mut String, field: &str) {
        out.push_str(&field.len().to_string());
        out.push(':');
        out.push_str(field);
    }
    let mut out = String::new();
    for spec in specs {
        out.push('T');
        match &spec.key {
            Some(key) => put(&mut out, key),
            None => out.push('-'),
        }
        put(&mut out, spec.channel.as_str());
        put(&mut out, &spec.text);
        out.push_str(&format!("L{}", spec.labels.len()));
        for label in &spec.labels {
            put(&mut out, &label.key);
            put(&mut out, &label.value);
        }
        out.push_str(&format!("D{}", spec.depends_on.len()));
        for dep in &spec.depends_on {
            match dep {
                TaskRef::Id(id) => {
                    out.push('i');
                    put(&mut out, id.as_str());
                }
                TaskRef::Key(key) => {
                    out.push('k');
                    put(&mut out, key);
                }
            }
        }
        match &spec.assignee {
            Some(who) => put(&mut out, who.as_str()),
            None => out.push('-'),
        }
    }
    sha256_hex(out.as_bytes())
}

/// Kahn's algorithm: a cycle leaves some task whose dependencies never all finish.
fn has_cycle(edges: &[Vec<usize>]) -> bool {
    let mut pending: Vec<usize> = edges.iter().map(Vec::len).collect();
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); edges.len()];
    for (task, deps) in edges.iter().enumerate() {
        for &dep in deps {
            if let Some(list) = dependents.get_mut(dep) {
                list.push(task);
            }
        }
    }
    let mut free: Vec<usize> = (0..edges.len()).filter(|&t| pending[t] == 0).collect();
    let mut finished = 0;
    while let Some(task) = free.pop() {
        finished += 1;
        for &next in &dependents[task] {
            pending[next] -= 1;
            if pending[next] == 0 {
                free.push(next);
            }
        }
    }
    finished < edges.len()
}
