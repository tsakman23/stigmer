//! The open-wait slots: the global cap, the per-credential cap, and the guard that gives both
//! back on every exit path.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;

use stigmer_core::{Principal, PrincipalKind, Role, TokenId};
use stigmer_store::CredentialScope;

use super::{acquire_wait_slot, WaitSlots};
use crate::authz::Authenticated;

/// A network caller holding credential `id`, or a local one (no credential) named `name`.
fn caller(name: &str, id: Option<&str>) -> Authenticated {
    Authenticated {
        principal: Principal::new(name).unwrap(),
        kind: PrincipalKind::Agent,
        scope: CredentialScope::Instance,
        role: Some(Role::Admin),
        credential: id.map(|i| TokenId::new(i).unwrap()),
    }
}

const ANN: &str = "00000000000000a1";
const BOB: &str = "00000000000000b2";
const WAIT: Duration = Duration::from_secs(5);

const PER_CREDENTIAL_REFUSAL: &str = "too many open waits for this credential; retry later";
const GLOBAL_REFUSAL: &str = "too many requests; retry later";

/// The refusal `acquire_wait_slot` gave, as its message: the 429 shape is checked through the
/// router in `tests/wait_slots.rs`.
fn refusal(result: Result<Option<super::WaitSlot<'_>>, crate::error::ApiError>) -> String {
    match result {
        Ok(_) => panic!("the wait was admitted"),
        Err(err) => format!("{err:?}"),
    }
}

#[test]
fn a_credential_gets_up_to_its_cap_and_no_more() {
    let slots = WaitSlots::new(10, 3);
    let ann = caller("ann", Some(ANN));
    let held: Vec<_> = (0..3)
        .map(|_| acquire_wait_slot(&slots, &ann, WAIT).unwrap())
        .collect();
    assert!(held.iter().all(Option::is_some));
    let refused = refusal(acquire_wait_slot(&slots, &ann, WAIT));
    assert!(refused.contains(PER_CREDENTIAL_REFUSAL), "{refused}");
    assert!(
        refused.contains("RateLimited") && refused.contains("Some(1)"),
        "{refused}"
    );
    // The refusal took nothing from the global cap.
    assert_eq!(slots.total.available_permits(), 7);
    // Another credential is counted on its own.
    assert!(acquire_wait_slot(&slots, &caller("bob", Some(BOB)), WAIT)
        .unwrap()
        .is_some());
}

#[test]
fn the_same_name_on_two_credentials_is_two_keys() {
    let slots = WaitSlots::new(10, 1);
    let _one = acquire_wait_slot(&slots, &caller("ann", Some(ANN)), WAIT).unwrap();
    assert!(acquire_wait_slot(&slots, &caller("ann", Some(BOB)), WAIT)
        .unwrap()
        .is_some());
}

#[test]
fn without_a_credential_the_claimed_name_is_the_key() {
    let slots = WaitSlots::new(10, 1);
    let _alice = acquire_wait_slot(&slots, &caller("alice", None), WAIT).unwrap();
    assert!(acquire_wait_slot(&slots, &caller("alice", None), WAIT).is_err());
    assert!(acquire_wait_slot(&slots, &caller("bob", None), WAIT)
        .unwrap()
        .is_some());
}

#[test]
fn a_request_that_does_not_wait_takes_nothing() {
    let slots = WaitSlots::new(1, 1);
    let ann = caller("ann", Some(ANN));
    assert!(acquire_wait_slot(&slots, &ann, Duration::ZERO)
        .unwrap()
        .is_none());
    assert_eq!(slots.total.available_permits(), 1);
    assert_eq!(slots.held().len(), 0);
}

#[test]
fn dropping_a_slot_frees_it_and_removes_the_entry_at_zero() {
    let slots = WaitSlots::new(10, 2);
    let ann = caller("ann", Some(ANN));
    let first = acquire_wait_slot(&slots, &ann, WAIT).unwrap();
    let second = acquire_wait_slot(&slots, &ann, WAIT).unwrap();
    assert!(acquire_wait_slot(&slots, &ann, WAIT).is_err());
    drop(first);
    assert_eq!(slots.held().len(), 1);
    let third = acquire_wait_slot(&slots, &ann, WAIT).unwrap();
    drop(second);
    drop(third);
    assert_eq!(slots.held().len(), 0, "no entry is kept for a key at zero");
    assert_eq!(slots.total.available_permits(), 10);
}

#[test]
fn many_keys_leave_no_entries_behind() {
    let slots = WaitSlots::new(100, 1);
    for i in 0..50 {
        let who = caller(&format!("agent-{i}"), None);
        drop(acquire_wait_slot(&slots, &who, WAIT).unwrap());
    }
    assert_eq!(slots.held().len(), 0);
}

#[test]
fn a_panic_while_holding_a_slot_frees_it() {
    let slots = WaitSlots::new(1, 1);
    let ann = caller("ann", Some(ANN));
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _slot = acquire_wait_slot(&slots, &ann, WAIT).unwrap();
        panic!("the handler fails while waiting");
    }));
    assert!(unwound.is_err());
    assert_eq!(slots.held().len(), 0);
    assert_eq!(slots.total.available_permits(), 1);
    assert!(acquire_wait_slot(&slots, &ann, WAIT).unwrap().is_some());
}

#[test]
fn the_global_cap_refuses_before_any_credential_is_counted() {
    let slots = WaitSlots::new(1, 5);
    let _ann = acquire_wait_slot(&slots, &caller("ann", Some(ANN)), WAIT).unwrap();
    let refused = refusal(acquire_wait_slot(&slots, &caller("bob", Some(BOB)), WAIT));
    assert!(refused.contains(GLOBAL_REFUSAL), "{refused}");
    assert_eq!(slots.held().len(), 1, "the refused caller left no entry");
}

#[test]
fn a_per_credential_cap_of_zero_counts_as_one() {
    let slots = WaitSlots::new(10, 0);
    let ann = caller("ann", Some(ANN));
    let _one = acquire_wait_slot(&slots, &ann, WAIT).unwrap();
    assert!(_one.is_some(), "a cap of 0 must not refuse every wait");
    let refused = refusal(acquire_wait_slot(&slots, &ann, WAIT));
    assert!(refused.contains(PER_CREDENTIAL_REFUSAL), "{refused}");
}
