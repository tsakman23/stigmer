//! Credentials: storing, finding, touching and revoking them, and issuing members new ones.

use std::sync::Arc;

use stigmer_core::{BoardId, PrincipalKind, Role};
use stigmer_store::{
    ConflictKind, Credential, CredentialScope, Entity, IdentityStore, NewCredential, Store,
    StoreError,
};

use crate::identity::{credential, not_found, token_id, NOW};
use crate::support::{board, ok, principal};
use crate::support::{
    board_archived, board_created, instance_token_issued, token_issued, token_revoked,
};

/// The credential `new` as freshly stored: never revoked or seen.
pub(crate) fn stored(new: &NewCredential) -> Credential {
    Credential {
        id: new.id.clone(),
        secret_hash: new.secret_hash,
        scope: new.scope.clone(),
        principal: new.principal.clone(),
        expires_at_ms: new.expires_at_ms,
        revoked_at_ms: None,
        last_seen_ms: None,
    }
}

pub(crate) async fn credential_roundtrip_and_find_unknown_is_none<S: IdentityStore>(store: S) {
    const SCENARIO: &str = "credential_roundtrip_and_find_unknown_is_none";
    let main = BoardId::main();
    // Created out of id order: listing goes by creation time.
    let later = credential(1, CredentialScope::Board(main.clone()), "alice");
    let earlier = credential(2, CredentialScope::Board(main.clone()), "bob");
    let instance = credential(3, CredentialScope::Instance, "root");
    for (c, at_ms) in [(&earlier, NOW), (&later, NOW + 1), (&instance, NOW + 2)] {
        ok(
            store
                .create_credential(c.clone(), token_issued(at_ms))
                .await,
            SCENARIO,
        );
    }
    for c in [&later, &earlier, &instance] {
        assert_eq!(
            store.find_credential(&c.id).await,
            Ok(Some(stored(c))),
            "{SCENARIO}: find {}",
            c.id
        );
    }
    assert_eq!(
        store.find_credential(&token_id(9)).await,
        Ok(None),
        "{SCENARIO}: unknown id"
    );

    assert_eq!(
        store.touch_credential(&later.id, NOW + 10).await,
        Ok(()),
        "{SCENARIO}"
    );
    let touched = Credential {
        last_seen_ms: Some(NOW + 10),
        ..stored(&later)
    };
    assert_eq!(
        store.find_credential(&later.id).await,
        Ok(Some(touched.clone())),
        "{SCENARIO}: touch records last use"
    );
    assert_eq!(
        store.touch_credential(&token_id(9), NOW).await,
        Err(not_found(Entity::Credential, token_id(9))),
        "{SCENARIO}: touch unknown"
    );
    assert_eq!(
        store.list_credentials(&main).await,
        Ok(vec![stored(&earlier), touched]),
        "{SCENARIO}: the board's credentials, oldest first, no instance credential"
    );
}

pub(crate) async fn touch_credential_moves_last_seen_forward_and_never_back<S: IdentityStore>(
    store: S,
) {
    const SCENARIO: &str = "touch_credential_moves_last_seen_forward_and_never_back";
    let c = credential(1, CredentialScope::Board(BoardId::main()), "alice");
    ok(
        store.create_credential(c.clone(), token_issued(NOW)).await,
        SCENARIO,
    );
    for (at_ms, expected) in [
        (NOW + 10, NOW + 10),
        (NOW + 5, NOW + 10),
        (NOW + 10, NOW + 10),
        (NOW + 11, NOW + 11),
        (NOW - 1, NOW + 11),
    ] {
        assert_eq!(
            store.touch_credential(&c.id, at_ms).await,
            Ok(()),
            "{SCENARIO}: touch at {at_ms}"
        );
        assert_eq!(
            store.find_credential(&c.id).await,
            Ok(Some(Credential {
                last_seen_ms: Some(expected),
                ..stored(&c)
            })),
            "{SCENARIO}: last seen after a touch at {at_ms}, nothing else changed"
        );
    }
    assert_eq!(
        store.touch_credential(&token_id(9), NOW).await,
        Err(not_found(Entity::Credential, token_id(9))),
        "{SCENARIO}: touching an unknown credential"
    );
}

pub(crate) async fn revoke_credential_is_idempotent<S: IdentityStore>(store: S) {
    const SCENARIO: &str = "revoke_credential_is_idempotent";
    let c = credential(1, CredentialScope::Board(BoardId::main()), "alice");
    ok(
        store.create_credential(c.clone(), token_issued(NOW)).await,
        SCENARIO,
    );
    for at_ms in [NOW + 1, NOW + 2] {
        let revoked = store.revoke_credential(&c.id, token_revoked(at_ms)).await;
        assert_eq!(revoked, Ok(()), "{SCENARIO}: revoke at {at_ms}");
    }
    let found = ok(store.find_credential(&c.id).await, SCENARIO);
    assert_eq!(
        found.and_then(|f| f.revoked_at_ms),
        Some(NOW + 1),
        "{SCENARIO}: the first revocation time is kept"
    );
    assert_eq!(
        store
            .revoke_credential(&token_id(9), token_revoked(NOW))
            .await,
        Err(not_found(Entity::Credential, token_id(9))),
        "{SCENARIO}: revoke unknown"
    );
}

pub(crate) async fn archive_style_revoke_keeps_admins_when_asked<S: Store + IdentityStore>(
    store: S,
) {
    const SCENARIO: &str = "archive_style_revoke_keeps_admins_when_asked";
    let (main, research) = (BoardId::main(), board("research"));
    ok(
        store
            .create_board(&research, None, board_created(&research, NOW))
            .await,
        SCENARIO,
    );
    let members = [
        (&main, "ann", Role::Admin),
        (&main, "bob", Role::Member),
        (&main, "cat", Role::Bridge),
        (&research, "bob", Role::Admin),
    ];
    for (on, name, role) in members {
        let added = store
            .add_member(on, &principal(name), PrincipalKind::Human, role, NOW)
            .await;
        ok(added, format_args!("{SCENARIO}: add {name} on {on}"));
    }
    let creds = [
        credential(1, CredentialScope::Board(main.clone()), "ann"),
        credential(2, CredentialScope::Board(main.clone()), "bob"),
        credential(3, CredentialScope::Board(main.clone()), "cat"),
        credential(4, CredentialScope::Board(research.clone()), "bob"),
        credential(5, CredentialScope::Instance, "ann"),
    ];
    for c in creds {
        ok(
            store.create_credential(c, token_issued(NOW)).await,
            SCENARIO,
        );
    }
    let revoked_at = |n: u8| {
        let store = &store;
        async move {
            let found = ok(store.find_credential(&token_id(n)).await, SCENARIO);
            found.and_then(|c| c.revoked_at_ms)
        }
    };

    assert_eq!(
        store.revoke_board_credentials(&main, true, NOW + 1).await,
        Ok(2),
        "{SCENARIO}: bob and cat revoked, admin ann kept"
    );
    for (n, expected) in [
        (1, None),
        (2, Some(NOW + 1)),
        (3, Some(NOW + 1)),
        (4, None),
        (5, None),
    ] {
        assert_eq!(revoked_at(n).await, expected, "{SCENARIO}: credential {n}");
    }

    assert_eq!(
        store.revoke_board_credentials(&main, false, NOW + 2).await,
        Ok(1),
        "{SCENARIO}: then ann too"
    );
    for (n, expected) in [(1, Some(NOW + 2)), (2, Some(NOW + 1)), (4, None), (5, None)] {
        assert_eq!(
            revoked_at(n).await,
            expected,
            "{SCENARIO}: credential {n} after all"
        );
    }
}

pub(crate) async fn revoke_instance_credentials_except_spares_the_kept_one_and_board_credentials<
    S: IdentityStore,
>(
    store: S,
) {
    const SCENARIO: &str =
        "revoke_instance_credentials_except_spares_the_kept_one_and_board_credentials";
    let creds = [
        credential(1, CredentialScope::Instance, "instance-admin"),
        credential(2, CredentialScope::Instance, "instance-admin"),
        credential(3, CredentialScope::Instance, "instance-admin"),
        credential(4, CredentialScope::Board(BoardId::main()), "alice"),
    ];
    for c in creds {
        ok(
            store.create_credential(c, token_issued(NOW)).await,
            SCENARIO,
        );
    }
    ok(
        store
            .revoke_credential(&token_id(3), token_revoked(NOW))
            .await,
        SCENARIO,
    );

    assert_eq!(
        store
            .revoke_instance_credentials_except(&token_id(2), NOW + 5)
            .await,
        Ok(1),
        "{SCENARIO}: only the other live instance credential is counted"
    );
    for (n, expected) in [(1, Some(NOW + 5)), (2, None), (3, Some(NOW)), (4, None)] {
        let found = ok(store.find_credential(&token_id(n)).await, SCENARIO);
        assert_eq!(
            found.and_then(|c| c.revoked_at_ms),
            expected,
            "{SCENARIO}: credential {n}"
        );
    }
    assert_eq!(
        store
            .revoke_instance_credentials_except(&token_id(2), NOW + 6)
            .await,
        Ok(0),
        "{SCENARIO}: a second call has nothing left to revoke"
    );
}

pub(crate) async fn replace_instance_credential_stores_the_new_one_and_revokes_the_rest_atomically<
    S: IdentityStore,
>(
    store: S,
) {
    const SCENARIO: &str =
        "replace_instance_credential_stores_the_new_one_and_revokes_the_rest_atomically";
    let old = credential(1, CredentialScope::Instance, "instance-admin");
    let board_token = credential(4, CredentialScope::Board(BoardId::main()), "alice");
    ok(
        store.create_credential(old, token_issued(NOW)).await,
        SCENARIO,
    );
    ok(
        store
            .create_credential(board_token, token_issued(NOW))
            .await,
        SCENARIO,
    );

    let new = credential(5, CredentialScope::Instance, "instance-admin");
    assert_eq!(
        store
            .replace_instance_credential(new.clone(), instance_token_issued(NOW + 1))
            .await,
        Ok(1),
        "{SCENARIO}: the old instance credential is revoked"
    );
    assert_eq!(
        store.find_credential(&new.id).await,
        Ok(Some(stored(&new))),
        "{SCENARIO}: the new credential is stored and live"
    );
    for (n, expected) in [(1, Some(NOW + 1)), (4, None)] {
        let found = ok(store.find_credential(&token_id(n)).await, SCENARIO);
        assert_eq!(
            found.and_then(|c| c.revoked_at_ms),
            expected,
            "{SCENARIO}: credential {n}"
        );
    }

    // A replacement that cannot be stored (its id is taken) revokes nothing.
    ok(
        store
            .create_credential(
                credential(6, CredentialScope::Instance, "instance-admin"),
                token_issued(NOW),
            )
            .await,
        SCENARIO,
    );
    let clash = credential(5, CredentialScope::Instance, "instance-admin");
    assert!(
        store
            .replace_instance_credential(clash, instance_token_issued(NOW + 2))
            .await
            .is_err(),
        "{SCENARIO}: a duplicate id is refused"
    );
    for n in [5, 6] {
        let found = ok(store.find_credential(&token_id(n)).await, SCENARIO);
        assert_eq!(
            found.and_then(|c| c.revoked_at_ms),
            None,
            "{SCENARIO}: credential {n} stays live after the failed replacement"
        );
    }

    // Only an instance credential can replace the instance credentials.
    let scoped = credential(7, CredentialScope::Board(BoardId::main()), "alice");
    assert!(
        store
            .replace_instance_credential(scoped, instance_token_issued(NOW + 3))
            .await
            .is_err(),
        "{SCENARIO}: a board credential is refused"
    );
    assert_eq!(
        store.find_credential(&token_id(7)).await,
        Ok(None),
        "{SCENARIO}: nothing stored"
    );
    let found = ok(store.find_credential(&token_id(6)).await, SCENARIO);
    assert_eq!(found.and_then(|c| c.revoked_at_ms), None, "{SCENARIO}");
}

/// How many rows the security log holds.
async fn log_len<S: IdentityStore>(store: &S, scenario: &str) -> usize {
    ok(store.security_log(1_000).await, scenario).len()
}

/// How many live credentials the issue scenarios let a member hold.
const CAP: u32 = 3;

pub(crate) async fn issue_member_credential_keeps_the_member_and_stops_at_the_cap<
    S: Store + IdentityStore,
>(
    store: S,
) {
    const SCENARIO: &str = "issue_member_credential_keeps_the_member_and_stops_at_the_cap";
    let main = BoardId::main();
    let bob = ok(
        store
            .add_member(
                &main,
                &principal("bob"),
                PrincipalKind::Agent,
                Role::Member,
                NOW,
            )
            .await,
        SCENARIO,
    );
    let on_main = |n: u8| credential(n, CredentialScope::Board(main.clone()), "bob");
    // An expired credential does not count towards the cap.
    let mut expired = on_main(1);
    expired.expires_at_ms = NOW;
    assert_eq!(
        store
            .issue_member_credential(expired, CAP, token_issued(NOW - 1))
            .await,
        Ok(bob.clone()),
        "{SCENARIO}: issued"
    );
    for n in 2..=4 {
        assert_eq!(
            store
                .issue_member_credential(on_main(n), CAP, token_issued(NOW))
                .await,
            Ok(bob.clone()),
            "{SCENARIO}: credential {n}, the member as stored"
        );
        let stored_at = ok(store.find_credential(&token_id(n)).await, SCENARIO);
        assert_eq!(
            stored_at,
            Some(stored(&on_main(n))),
            "{SCENARIO}: {n} stored"
        );
    }
    let before = log_len(&store, SCENARIO).await;
    assert_eq!(
        store
            .issue_member_credential(on_main(5), CAP, token_issued(NOW))
            .await,
        Err(StoreError::Conflict(ConflictKind::TooManyTokens)),
        "{SCENARIO}: a fourth live credential"
    );
    assert_eq!(
        store.find_credential(&token_id(5)).await,
        Ok(None),
        "{SCENARIO}: the refused credential is not stored"
    );
    assert_eq!(
        log_len(&store, SCENARIO).await,
        before,
        "{SCENARIO}: no row for a refusal"
    );
    // A revoked credential frees its place; the others stay as they were.
    ok(
        store
            .revoke_credential(&token_id(2), token_revoked(NOW))
            .await,
        SCENARIO,
    );
    assert_eq!(
        store
            .issue_member_credential(on_main(5), CAP, token_issued(NOW))
            .await,
        Ok(bob.clone()),
        "{SCENARIO}: after a revocation"
    );
    assert_eq!(
        log_len(&store, SCENARIO).await,
        before + 2,
        "{SCENARIO}: revoke and issue rows"
    );
    let revoked = ok(store.find_credential(&token_id(2)).await, SCENARIO);
    assert_eq!(
        revoked.and_then(|c| c.revoked_at_ms),
        Some(NOW),
        "{SCENARIO}: the revoked credential stays revoked"
    );
    let live = ok(store.list_credentials(&main).await, SCENARIO)
        .into_iter()
        .filter(|c| c.revoked_at_ms.is_none() && c.expires_at_ms > NOW)
        .count();
    assert_eq!(
        live, CAP as usize,
        "{SCENARIO}: live credentials at the cap"
    );
}

pub(crate) async fn issue_member_credential_refuses_what_is_not_a_live_member<
    S: Store + IdentityStore,
>(
    store: S,
) {
    const SCENARIO: &str = "issue_member_credential_refuses_what_is_not_a_live_member";
    let (main, ops, gone) = (BoardId::main(), board("ops"), board("gone"));
    ok(
        store
            .create_board(&ops, None, board_created(&ops, NOW))
            .await,
        SCENARIO,
    );
    for on in [&main, &ops] {
        ok(
            store
                .add_member(
                    on,
                    &principal("ann"),
                    PrincipalKind::Human,
                    Role::Admin,
                    NOW,
                )
                .await,
            SCENARIO,
        );
    }
    ok(
        store.archive_board(&ops, board_archived(&ops, NOW)).await,
        SCENARIO,
    );
    let before = log_len(&store, SCENARIO).await;
    let cases = [
        (
            credential(1, CredentialScope::Board(main.clone()), "bob"),
            not_found(Entity::Member, "bob"),
            "not a member",
        ),
        (
            credential(2, CredentialScope::Board(gone.clone()), "ann"),
            not_found(Entity::Board, &gone),
            "unknown board",
        ),
        (
            credential(3, CredentialScope::Board(ops.clone()), "ann"),
            StoreError::Conflict(ConflictKind::BoardArchived),
            "archived board",
        ),
    ];
    for (new, want, what) in cases {
        let id = new.id.clone();
        assert_eq!(
            store
                .issue_member_credential(new, CAP, token_issued(NOW))
                .await,
            Err(want),
            "{SCENARIO}: {what}"
        );
        assert_eq!(
            store.find_credential(&id).await,
            Ok(None),
            "{SCENARIO}: {what}"
        );
    }
    let instance = credential(4, CredentialScope::Instance, "ann");
    assert!(
        matches!(
            store
                .issue_member_credential(instance, CAP, token_issued(NOW))
                .await,
            Err(StoreError::Backend(_))
        ),
        "{SCENARIO}: the instance scope"
    );
    assert_eq!(
        store.find_credential(&token_id(4)).await,
        Ok(None),
        "{SCENARIO}"
    );
    assert_eq!(
        log_len(&store, SCENARIO).await,
        before,
        "{SCENARIO}: no row for any refusal"
    );
}

pub(crate) async fn concurrent_issues_never_pass_the_cap<S: Store + IdentityStore>(store: S) {
    const SCENARIO: &str = "concurrent_issues_never_pass_the_cap";
    const TASKS: u8 = 20;
    let main = BoardId::main();
    ok(
        store
            .add_member(
                &main,
                &principal("bob"),
                PrincipalKind::Agent,
                Role::Member,
                NOW,
            )
            .await,
        SCENARIO,
    );
    let store = Arc::new(store);
    let handles: Vec<_> = (1..=TASKS)
        .map(|n| {
            let store = Arc::clone(&store);
            let new = credential(n, CredentialScope::Board(main.clone()), "bob");
            tokio::spawn(async move {
                store
                    .issue_member_credential(new, CAP, token_issued(NOW))
                    .await
            })
        })
        .collect();
    let mut issued = 0;
    for handle in handles {
        match ok(handle.await, format_args!("{SCENARIO}: task failed")) {
            Ok(_) => issued += 1,
            Err(e) => assert_eq!(
                e,
                StoreError::Conflict(ConflictKind::TooManyTokens),
                "{SCENARIO}: a refused issue"
            ),
        }
    }
    assert_eq!(issued, CAP, "{SCENARIO}: exactly the cap is issued");
    let stored = ok(store.list_credentials(&main).await, SCENARIO);
    assert_eq!(
        stored.len(),
        CAP as usize,
        "{SCENARIO}: exactly the cap is stored"
    );
}
