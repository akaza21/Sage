//! What changed between two versions of a JSON answer, so a repeated read sends only that.
//! The edits are a flat list, because the wire limits how deep a frame may nest.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JsonPatch(Vec<Edit>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Edit {
    at: Vec<Step>,
    #[serde(flatten)]
    change: Change,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum Step {
    Item(usize),
    Field(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Change {
    Set(Value),
    Append(String),
    Add(String, Value),
    Remove(String),
    Items(Vec<Items>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Items {
    Kept { from: usize, count: usize },
    New(Value),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the changes do not fit the version they were made for")]
pub struct PatchMismatch;

impl JsonPatch {
    pub const fn empty() -> Self {
        Self(Vec::new())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn whole(value: Value) -> Self {
        Self(vec![Edit {
            at: Vec::new(),
            change: Change::Set(value),
        }])
    }

    pub fn between(old: &Value, new: &Value) -> Self {
        let mut edits = Vec::new();
        collect(old, new, &mut Vec::new(), &mut edits);
        Self(edits)
    }

    pub fn apply(self, value: &mut Value) -> Result<(), PatchMismatch> {
        self.0.into_iter().try_for_each(|edit| edit.apply(value))
    }
}

impl Edit {
    fn apply(self, root: &mut Value) -> Result<(), PatchMismatch> {
        let mut target = root;
        for step in &self.at {
            let next = match step {
                Step::Item(index) => target.get_mut(index),
                Step::Field(name) => target.get_mut(name),
            };
            target = next.ok_or(PatchMismatch)?;
        }
        match (self.change, target) {
            (Change::Set(value), target) => *target = value,
            (Change::Append(added), Value::String(text)) => text.push_str(&added),
            (Change::Add(name, value), Value::Object(fields)) => {
                fields.insert(name, value);
            }
            (Change::Remove(name), Value::Object(fields)) => {
                fields.remove(&name).ok_or(PatchMismatch)?;
            }
            (Change::Items(parts), Value::Array(items)) => rearrange(parts, items)?,
            _ => return Err(PatchMismatch),
        }
        Ok(())
    }
}

fn collect(old: &Value, new: &Value, at: &mut Vec<Step>, edits: &mut Vec<Edit>) {
    if old == new {
        return;
    }
    let change = match (old, new) {
        (Value::Object(before), Value::Object(after)) => {
            for name in before.keys().filter(|name| !after.contains_key(*name)) {
                edits.push(Edit {
                    at: at.clone(),
                    change: Change::Remove(name.clone()),
                });
            }
            for (name, value) in after {
                let Some(earlier) = before.get(name) else {
                    edits.push(Edit {
                        at: at.clone(),
                        change: Change::Add(name.clone(), value.clone()),
                    });
                    continue;
                };
                at.push(Step::Field(name.clone()));
                collect(earlier, value, at, edits);
                at.pop();
            }
            return;
        }
        (Value::Array(before), Value::Array(after)) => {
            return collect_items(before, after, at, edits);
        }
        (Value::String(before), Value::String(after)) if !before.is_empty() => {
            match after.strip_prefix(before.as_str()) {
                Some(added) => Change::Append(added.to_owned()),
                None => Change::Set(new.clone()),
            }
        }
        _ => Change::Set(new.clone()),
    };
    edits.push(Edit {
        at: at.clone(),
        change,
    });
}

fn collect_items(old: &[Value], new: &[Value], at: &mut Vec<Step>, edits: &mut Vec<Edit>) {
    let mut parts = Vec::new();
    let mut changed = Vec::new();
    let mut next = 0;
    for (index, item) in new.iter().enumerate() {
        let rest = old.get(next..).unwrap_or_default();
        let same = rest.iter().position(|before| before == item);
        let pushed_down = new
            .get(index + 1)
            .is_some_and(|after| rest.first() == Some(after));
        if same.is_none() && (rest.is_empty() || pushed_down) {
            parts.push(Items::New(item.clone()));
            continue;
        }
        let from = next + same.unwrap_or_default();
        next = from + 1;
        if same.is_none() {
            changed.push((from, index));
        }
        match parts.last_mut() {
            Some(Items::Kept { from: start, count }) if *start + *count == from => *count += 1,
            _ => parts.push(Items::Kept { from, count: 1 }),
        }
    }
    let all_kept = [Items::Kept {
        from: 0,
        count: old.len(),
    }];
    if parts != all_kept {
        edits.push(Edit {
            at: at.clone(),
            change: Change::Items(parts),
        });
    }
    for (from, index) in changed {
        at.push(Step::Item(index));
        collect(&old[from], &new[index], at, edits);
        at.pop();
    }
}

fn rearrange(parts: Vec<Items>, items: &mut Vec<Value>) -> Result<(), PatchMismatch> {
    let mut old = std::mem::take(items);
    for part in parts {
        match part {
            Items::Kept { from, count } => {
                let end = from.checked_add(count).ok_or(PatchMismatch)?;
                let kept = old.get_mut(from..end).ok_or(PatchMismatch)?;
                items.extend(kept.iter_mut().map(Value::take));
            }
            Items::New(item) => items.push(item),
        }
    }
    Ok(())
}
