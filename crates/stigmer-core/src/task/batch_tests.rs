//! Batch checks: limits, keys, self-dependencies and cycles.

use super::*;
use crate::{ChannelPath, Label, MessageId};

fn spec(key: &str, needs: &[&str]) -> NewTaskSpec {
    NewTaskSpec {
        key: Some(key.to_owned()),
        channel: ChannelPath::new("eng/ops").unwrap(),
        text: "do the thing".to_owned(),
        labels: vec![],
        depends_on: needs
            .iter()
            .map(|k| TaskRef::Key((*k).to_owned()))
            .collect(),
        assignee: None,
    }
}

fn existing(n: u32) -> TaskRef {
    TaskRef::Id(MessageId::new(&format!("msg_{n:024x}")).unwrap())
}

#[test]
fn a_plan_with_a_diamond_and_existing_tasks_is_accepted() {
    let mut d = spec("d", &["b", "c"]);
    d.depends_on.push(existing(9));
    let batch = [spec("a", &[]), spec("b", &["a"]), spec("c", &["a"]), d];
    assert_eq!(check_batch(&batch), Ok(()));
    let mut keyless = spec("x", &[]);
    keyless.key = None;
    assert_eq!(check_batch(&[keyless]), Ok(()));
}

#[test]
fn empty_and_oversized_batches_are_refused() {
    assert_eq!(check_batch(&[]), Err(TaskError::EmptyBatch));
    let many: Vec<_> = (0..=MAX_BATCH)
        .map(|i| spec(&format!("t{i}"), &[]))
        .collect();
    assert_eq!(
        check_batch(&many),
        Err(TaskError::TooMany {
            what: "tasks in a batch",
            max: MAX_BATCH
        })
    );
    assert_eq!(check_batch(&many[..MAX_BATCH]), Ok(()));
}

#[test]
fn more_than_32_dependencies_are_refused() {
    let mut t = spec("a", &[]);
    t.depends_on = (0..=MAX_DEPENDENCIES as u32).map(existing).collect();
    assert_eq!(
        check_batch(&[t.clone()]),
        Err(TaskError::TooMany {
            what: "dependencies",
            max: MAX_DEPENDENCIES
        })
    );
    t.depends_on.pop();
    assert_eq!(check_batch(&[t]), Ok(()));
}

#[test]
fn a_task_cannot_depend_on_itself() {
    assert_eq!(
        check_batch(&[spec("a", &["a"])]),
        Err(TaskError::SelfDependency { index: 0 })
    );
}

#[test]
fn a_cycle_across_the_batch_is_refused() {
    let batch = [
        spec("a", &["c"]),
        spec("b", &["a"]),
        spec("c", &["b"]),
        spec("d", &[]),
    ];
    assert_eq!(check_batch(&batch), Err(TaskError::Cycle));
    assert_eq!(
        check_batch(&[spec("a", &["b"]), spec("b", &["a"])]),
        Err(TaskError::Cycle)
    );
}

#[test]
fn keys_must_be_valid_unique_and_known() {
    assert_eq!(
        check_batch(&[spec("a", &[]), spec("a", &[])]),
        Err(TaskError::DuplicateKey { index: 1 })
    );
    assert_eq!(
        check_batch(&[spec("a", &["zz"])]),
        Err(TaskError::UnknownKey { index: 0 })
    );
    for bad in [
        "",
        "Has Space",
        "<b>",
        "\u{202e}x",
        &"k".repeat(MAX_TASK_KEY_CHARS + 1),
    ] {
        assert_eq!(
            check_batch(&[spec(bad, &[])]),
            Err(TaskError::BadKey { index: 0 }),
            "{bad:?}"
        );
    }
    let mut no_key = spec("x", &["a"]);
    no_key.key = None;
    assert_eq!(check_batch(&[spec("a", &[]), no_key]), Ok(()));
}

#[test]
fn a_dependency_named_twice_is_refused() {
    assert_eq!(
        check_batch(&[spec("a", &[]), spec("b", &["a", "a"])]),
        Err(TaskError::DuplicateDependency { index: 1 })
    );
    let mut t = spec("a", &[]);
    t.depends_on = vec![existing(1), existing(1)];
    assert_eq!(
        check_batch(&[t]),
        Err(TaskError::DuplicateDependency { index: 0 })
    );
}

#[test]
fn the_brief_and_labels_follow_the_message_rules() {
    let mut t = spec("a", &[]);
    t.text = "a".repeat(MAX_TASK_TEXT_CHARS);
    assert_eq!(check_batch(&[t.clone()]), Ok(()));
    t.text.push('a');
    assert_eq!(
        check_batch(&[t.clone()]),
        Err(TaskError::Invalid {
            index: 0,
            source: CoreError::TooLong {
                max: MAX_TASK_TEXT_CHARS
            }
        })
    );
    t.text = String::new();
    assert!(matches!(
        check_batch(&[t.clone()]),
        Err(TaskError::Invalid { index: 0, .. })
    ));
    t.text = "ok".to_owned();
    t.labels = (0..=MAX_TASK_LABELS)
        .map(|i| Label::new(&format!("k{i}"), "v").unwrap())
        .collect();
    assert_eq!(
        check_batch(&[t]),
        Err(TaskError::Invalid {
            index: 0,
            source: CoreError::TooManyLabels {
                max: MAX_TASK_LABELS
            }
        })
    );
}

#[test]
fn errors_never_echo_task_text_or_keys() {
    let mut t = spec("secret-key", &["secret-key"]);
    t.text = "\u{202e}<script>".to_owned();
    let msg = check_batch(&[t]).unwrap_err().to_string();
    assert!(
        !msg.contains("secret-key") && !msg.contains("script"),
        "{msg}"
    );
}

#[test]
fn the_fingerprint_tells_every_field_apart() {
    let base = vec![spec("a", &[]), spec("b", &["a"])];
    assert_eq!(batch_fingerprint(&base), batch_fingerprint(&base.clone()));
    type Change = Box<dyn Fn(&mut Vec<NewTaskSpec>)>;
    let variants: Vec<Change> = vec![
        Box::new(|b| b[0].key = Some("z".into())),
        Box::new(|b| b[0].key = None),
        Box::new(|b| b[0].channel = ChannelPath::new("eng").unwrap()),
        Box::new(|b| b[0].text.push('!')),
        Box::new(|b| b[0].labels.push(Label::new("k", "v").unwrap())),
        Box::new(|b| b[1].depends_on = vec![existing(1)]),
        Box::new(|b| b[1].depends_on.clear()),
        Box::new(|b| b[0].assignee = Some(crate::Principal::new("bob").unwrap())),
        Box::new(|b| b.swap(0, 1)),
        Box::new(|b| {
            b.pop();
        }),
    ];
    for (n, change) in variants.iter().enumerate() {
        let mut other = base.clone();
        change(&mut other);
        assert_ne!(
            batch_fingerprint(&base),
            batch_fingerprint(&other),
            "variant {n}"
        );
    }
    // Field boundaries cannot be shifted: text "ab" + no labels differs from text "a" + more.
    let mut x = spec("a", &[]);
    x.text = "1:b".into();
    let mut y = spec("a", &[]);
    y.text = "1".into();
    assert_ne!(batch_fingerprint(&[x]), batch_fingerprint(&[y]));
}
