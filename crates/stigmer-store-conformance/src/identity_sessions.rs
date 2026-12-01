//! Browser sessions: storing, finding, touching, revoking and deleting them, with their
//! security log rows.

use std::sync::Arc;

use stigmer_core::{BoardId, SessionId};
use stigmer_store::{
    CredentialScope, Entity, IdentityStore, SecurityEvent, SecurityEventKind, Session,
};

use crate::identity::{credential, hash_of, not_found, token_id, HOUR, NOW};
use crate::support::{audit, fail, log_of, ok, spawn_across, token_issued};

/// The session id `n` as 16 hex chars.
#[track_caller]
pub(crate) fn session_id(n: u8) -> SessionId {
    ok(SessionId::new(&format!("{n:016x}")), "test session id")
}

/// A live session with id `n` from credential `from`, started at [`NOW`] and valid for 8 hours.
pub(crate) fn session(n: u8, from: u8) -> Session {
    session_at(n, from, NOW)
}

/// A live session with id `n` from credential `from`, started at `at_ms` (the instant of its
/// `session_started` row) and valid for 8 hours.
pub(crate) fn session_at(n: u8, from: u8, at_ms: i64) -> Session {
    Session {
        id: session_id(n),
        secret_hash: hash_of(&format!("session-{n}")),
        credential_id: token_id(from),
        created_at_ms: at_ms,
        expires_at_ms: at_ms + 8 * HOUR,
        last_seen_ms: at_ms,
        revoked_at_ms: None,
    }
}

pub(crate) fn session_started(at_ms: i64) -> SecurityEvent {
    audit(SecurityEventKind::SessionStarted, None, at_ms)
}

pub(crate) fn session_ended(at_ms: i64) -> SecurityEvent {
    audit(SecurityEventKind::SessionEnded, None, at_ms)
}

/// Stores board credential `n` for `alice` on `main`.
async fn with_credential<S: IdentityStore>(store: &S, n: u8, scenario: &str) {
    let c = credential(n, CredentialScope::Board(BoardId::main()), "alice");
    ok(
        store.create_credential(c, token_issued(NOW)).await,
        format_args!("{scenario}: credential {n}"),
    );
}

/// The log rows of `kind`, oldest first.
async fn rows_of<S: IdentityStore>(
    store: &S,
    kind: SecurityEventKind,
    scenario: &str,
) -> Vec<SecurityEvent> {
    let rows = log_of(store, scenario).await;
    rows.into_iter().filter(|row| row.kind == kind).collect()
}

pub(crate) async fn session_roundtrip_writes_one_row_and_find_unknown_is_none<S: IdentityStore>(
    store: S,
) {
    const SCENARIO: &str = "session_roundtrip_writes_one_row_and_find_unknown_is_none";
    with_credential(&store, 1, SCENARIO).await;
    with_credential(&store, 2, SCENARIO).await;
    let first = session(1, 1);
    // Created at its audit instant, its other times stored as given, even one already revoked.
    let second = Session {
        created_at_ms: NOW + 1,
        expires_at_ms: NOW + 2 * HOUR,
        last_seen_ms: NOW + 5,
        revoked_at_ms: Some(NOW + 6),
        ..session(2, 2)
    };
    let mut started = Vec::new();
    for s in [&first, &second] {
        let row = session_started(s.created_at_ms);
        ok(
            store.create_session(s.clone(), row.clone()).await,
            format_args!("{SCENARIO}: create {}", s.id),
        );
        started.push(row);
    }
    for s in [&first, &second] {
        assert_eq!(
            store.find_session(&s.id).await,
            Ok(Some(s.clone())),
            "{SCENARIO}: find {}",
            s.id
        );
    }
    assert_eq!(
        store.find_session(&session_id(9)).await,
        Ok(None),
        "{SCENARIO}: unknown id"
    );
    assert_eq!(
        rows_of(&store, SecurityEventKind::SessionStarted, SCENARIO).await,
        started,
        "{SCENARIO}: one row per session, stored as given"
    );
}

pub(crate) async fn create_session_for_an_unknown_credential_is_not_found_and_stores_nothing<
    S: IdentityStore,
>(
    store: S,
) {
    const SCENARIO: &str =
        "create_session_for_an_unknown_credential_is_not_found_and_stores_nothing";
    with_credential(&store, 1, SCENARIO).await;
    let before = log_of(&store, SCENARIO).await;
    assert_eq!(
        store
            .create_session(session(1, 9), session_started(NOW))
            .await,
        Err(not_found(Entity::Credential, token_id(9))),
        "{SCENARIO}"
    );
    assert_eq!(
        store.find_session(&session_id(1)).await,
        Ok(None),
        "{SCENARIO}: no session stored"
    );
    assert_eq!(
        log_of(&store, SCENARIO).await,
        before,
        "{SCENARIO}: no row written"
    );
}

pub(crate) async fn touch_session_moves_last_seen_forward_and_never_back<S: IdentityStore>(
    store: S,
) {
    const SCENARIO: &str = "touch_session_moves_last_seen_forward_and_never_back";
    with_credential(&store, 1, SCENARIO).await;
    let s = session(1, 1);
    ok(
        store.create_session(s.clone(), session_started(NOW)).await,
        SCENARIO,
    );
    let before = log_of(&store, SCENARIO).await;
    for (at_ms, expected) in [
        (NOW + 10, NOW + 10),
        (NOW + 5, NOW + 10),
        (NOW + 10, NOW + 10),
        (NOW + 11, NOW + 11),
        (NOW - 1, NOW + 11),
    ] {
        assert_eq!(
            store.touch_session(&s.id, at_ms).await,
            Ok(()),
            "{SCENARIO}: touch at {at_ms}"
        );
        assert_eq!(
            store.find_session(&s.id).await,
            Ok(Some(Session {
                last_seen_ms: expected,
                ..s.clone()
            })),
            "{SCENARIO}: last seen after a touch at {at_ms}, nothing else changed"
        );
    }
    assert_eq!(
        store.touch_session(&session_id(9), NOW).await,
        Ok(()),
        "{SCENARIO}: touching an unknown session changes nothing"
    );
    assert_eq!(
        store.find_session(&session_id(9)).await,
        Ok(None),
        "{SCENARIO}: and creates nothing"
    );
    assert_eq!(
        log_of(&store, SCENARIO).await,
        before,
        "{SCENARIO}: touches write no rows"
    );
}

pub(crate) async fn revoke_session_is_true_once_and_writes_one_row<S: IdentityStore>(store: S) {
    const SCENARIO: &str = "revoke_session_is_true_once_and_writes_one_row";
    with_credential(&store, 1, SCENARIO).await;
    let (s, other) = (session(1, 1), session(2, 1));
    for each in [&s, &other] {
        ok(
            store
                .create_session(each.clone(), session_started(NOW))
                .await,
            SCENARIO,
        );
    }
    let ended = session_ended(NOW + 1);
    assert_eq!(
        store.revoke_session(&s.id, ended.clone()).await,
        Ok(true),
        "{SCENARIO}: the first revocation"
    );
    assert_eq!(
        store.revoke_session(&s.id, session_ended(NOW + 2)).await,
        Ok(false),
        "{SCENARIO}: a repeat"
    );
    assert_eq!(
        store
            .revoke_session(&session_id(9), session_ended(NOW + 3))
            .await,
        Ok(false),
        "{SCENARIO}: an unknown session"
    );
    assert_eq!(
        store.find_session(&s.id).await,
        Ok(Some(Session {
            revoked_at_ms: Some(NOW + 1),
            ..s.clone()
        })),
        "{SCENARIO}: revoked at the first revocation's audit instant, which is kept"
    );
    assert_eq!(
        store.find_session(&other.id).await,
        Ok(Some(other.clone())),
        "{SCENARIO}: the other session of the same credential stays live"
    );
    assert_eq!(
        rows_of(&store, SecurityEventKind::SessionEnded, SCENARIO).await,
        vec![ended],
        "{SCENARIO}: exactly one row, the first revocation's"
    );
}

pub(crate) async fn delete_expired_sessions_removes_only_expired_and_long_revoked_ones<
    S: IdentityStore,
>(
    store: S,
) {
    const SCENARIO: &str = "delete_expired_sessions_removes_only_expired_and_long_revoked_ones";
    let cutoff = NOW + 100;
    with_credential(&store, 1, SCENARIO).await;
    // (session, deleted by a sweep at `cutoff`)
    let cases = [
        // Live, expires after the cutoff.
        (
            Session {
                expires_at_ms: cutoff + 1,
                ..session(1, 1)
            },
            false,
        ),
        // Expires exactly at the cutoff: not before it.
        (
            Session {
                expires_at_ms: cutoff,
                ..session(2, 1)
            },
            false,
        ),
        // Expired before the cutoff.
        (
            Session {
                expires_at_ms: cutoff - 1,
                ..session(3, 1)
            },
            true,
        ),
        // Still within its lifetime but revoked before the cutoff.
        (
            Session {
                expires_at_ms: cutoff + HOUR,
                revoked_at_ms: Some(cutoff - 1),
                ..session(4, 1)
            },
            true,
        ),
        // Revoked exactly at the cutoff, or after it: kept for now.
        (
            Session {
                expires_at_ms: cutoff + HOUR,
                revoked_at_ms: Some(cutoff),
                ..session(5, 1)
            },
            false,
        ),
        (
            Session {
                expires_at_ms: cutoff + HOUR,
                revoked_at_ms: Some(cutoff + 1),
                ..session(6, 1)
            },
            false,
        ),
    ];
    for (s, _) in &cases {
        ok(
            store.create_session(s.clone(), session_started(NOW)).await,
            SCENARIO,
        );
    }
    let before = log_of(&store, SCENARIO).await;
    assert_eq!(
        store.delete_expired_sessions(cutoff).await,
        Ok(2),
        "{SCENARIO}: the expired one and the long-revoked one"
    );
    for (s, deleted) in &cases {
        let expected = if *deleted { None } else { Some(s.clone()) };
        assert_eq!(
            store.find_session(&s.id).await,
            Ok(expected),
            "{SCENARIO}: session {} (deleted: {deleted})",
            s.id
        );
    }
    assert_eq!(
        store.delete_expired_sessions(cutoff).await,
        Ok(0),
        "{SCENARIO}: a second sweep finds nothing"
    );
    assert_eq!(
        log_of(&store, SCENARIO).await,
        before,
        "{SCENARIO}: sweeps write no rows"
    );
    assert_eq!(
        store
            .find_credential(&token_id(1))
            .await
            .map(|c| c.is_some()),
        Ok(true),
        "{SCENARIO}: the credential stays"
    );
}

/// Two handles: a session started through one is found, touched and revoked through the other,
/// and twenty revocations racing across both report `true` exactly once and write one row.
pub(crate) async fn session_started_on_one_handle_is_found_and_revoked_once_from_either<
    S: IdentityStore,
>(
    a: S,
    b: S,
) {
    const SCENARIO: &str = "session_started_on_one_handle_is_found_and_revoked_once_from_either";
    const TASKS: usize = 20;
    with_credential(&a, 1, SCENARIO).await;
    for (n, (starter, other)) in [(1, (&a, &b)), (2, (&b, &a))] {
        let s = session(n, 1);
        ok(
            starter
                .create_session(s.clone(), session_started(NOW))
                .await,
            format_args!("{SCENARIO}: start {n}"),
        );
        assert_eq!(
            other.find_session(&s.id).await,
            Ok(Some(s.clone())),
            "{SCENARIO}: session {n} through the other handle"
        );
        ok(other.touch_session(&s.id, NOW + 7).await, SCENARIO);
        let seen = ok(starter.find_session(&s.id).await, SCENARIO);
        assert_eq!(
            seen.map(|found| found.last_seen_ms),
            Some(NOW + 7),
            "{SCENARIO}: the starting handle sees the touch of session {n}"
        );
    }

    let handles = [Arc::new(a), Arc::new(b)];
    for n in [1, 2] {
        let id = session_id(n);
        let results = spawn_across(&handles, TASKS, SCENARIO, |store, i| {
            let id = id.clone();
            async move {
                let at_ms = NOW + 10 + ok(i64::try_from(i), "task number");
                store.revoke_session(&id, session_ended(at_ms)).await
            }
        })
        .await;
        let mut winners = 0;
        for result in results {
            if ok(result, format_args!("{SCENARIO}: revoke {n}")) {
                winners += 1;
            }
        }
        assert_eq!(
            winners, 1,
            "{SCENARIO}: session {n} revoked by exactly one call"
        );
        let ended = rows_of(
            handles[0].as_ref(),
            SecurityEventKind::SessionEnded,
            SCENARIO,
        )
        .await;
        let Some(row) = ended.last() else {
            fail(format_args!("{SCENARIO}: no row for session {n}"));
        };
        for (h, store) in handles.iter().enumerate() {
            let found = ok(store.find_session(&id).await, SCENARIO);
            assert_eq!(
                found.and_then(|s| s.revoked_at_ms),
                Some(row.at_ms),
                "{SCENARIO}: session {n} revoked through handle {h}, at the winner's time"
            );
        }
    }
    let ended = rows_of(
        handles[0].as_ref(),
        SecurityEventKind::SessionEnded,
        SCENARIO,
    )
    .await;
    assert_eq!(ended.len(), 2, "{SCENARIO}: one row per session: {ended:?}");
}
