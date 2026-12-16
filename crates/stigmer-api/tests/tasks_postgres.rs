//! Two routers on one Postgres database, as two servers would be: a waiting claim on one wakes
//! for a task created through the other, a claim race across both has one winner, and a waiting
//! claim holds no pooled connection.
//!
//! These need the test database (`STIGMER_TEST_DATABASE_URL`), so they live in `with_postgres`.

mod common;

mod with_postgres {
    use std::sync::atomic::AtomicI64;
    use std::sync::Arc;
    use std::time::Duration;

    use axum::Router;
    use serde_json::json;
    use stigmer_api::{router, ApiConfig, RoleAuthorize};
    use stigmer_core::{PrincipalKind, Role};
    use stigmer_store::IdentityStore;
    use stigmer_store_postgres::testing::{database_url, store_with_poll, TestSchema, HOURLY_POLL};
    use stigmer_store_postgres::PgStore;
    use tokio::sync::watch;

    use super::common::*;

    struct Pair {
        a: Router,
        b: Router,
        store_a: Arc<PgStore>,
        _shutdown: watch::Sender<bool>,
        // Dropped last: the schema goes once both stores are done with it.
        _schema: TestSchema,
    }

    /// Two stores on one fresh schema, each behind its own network-mode router. Both poll the
    /// heads only hourly, so a wake across them can only come from LISTEN/NOTIFY.
    async fn pair(test: &str) -> Option<Pair> {
        let url = database_url(test).unwrap()?;
        let schema = TestSchema::create(&url).await.unwrap();
        let store_a = Arc::new(store_with_poll(&schema, HOURLY_POLL).await.unwrap());
        let store_b = Arc::new(store_with_poll(&schema, HOURLY_POLL).await.unwrap());
        store_a
            .enable_network_mode(audit(SecurityEventKind::ModeEnabled, NOW))
            .await
            .unwrap();
        let (tx, rx) = watch::channel(false);
        let app = |store: &Arc<PgStore>| {
            let mut config = ApiConfig::network();
            let now = Arc::new(AtomicI64::new(NOW));
            config.clock = Arc::new(move || now.load(std::sync::atomic::Ordering::SeqCst));
            config.limits.auth_failures_per_minute = 10_000;
            router(Arc::clone(store), RoleAuthorize, rx.clone(), config)
        };
        Some(Pair {
            a: app(&store_a),
            b: app(&store_b),
            store_a,
            _shutdown: tx,
            _schema: schema,
        })
    }

    #[tokio::test]
    async fn a_claim_waiting_on_one_server_takes_a_task_created_on_the_other() {
        let Some(p) = pair("a_claim_waiting_on_one_server_takes_a_task_created_on_the_other").await
        else {
            return;
        };
        let main = board("main");
        let lead = member_of_kind(
            &*p.store_a,
            &main,
            "lead",
            PrincipalKind::Human,
            Role::Member,
        )
        .await;
        let worker = member_of_kind(
            &*p.store_a,
            &main,
            "worker",
            PrincipalKind::Human,
            Role::Member,
        )
        .await;
        let (a, token) = (p.a.clone(), worker.clone());
        let waiting =
            tokio::spawn(async move { claim(&a, &token, json!({"wait_seconds": 300})).await });
        until("the claim sleeps on server A", || {
            p.store_a.sleeping_waiters_for_tests(&main) == 1
        })
        .await;
        // Waiting holds no pooled connection (ADR 0005).
        assert_eq!(p.store_a.pool_in_use_for_tests(), 0);
        let task = one_task(&p.b, &lead, "made on B").await;
        let reply = tokio::time::timeout(Duration::from_secs(20), waiting)
            .await
            .expect("the claim wakes")
            .unwrap();
        assert_eq!(reply.json()["task"]["id"], task["id"], "{}", reply.body);
    }

    #[tokio::test]
    async fn a_claim_race_across_both_servers_has_one_winner() {
        let Some(p) = pair("a_claim_race_across_both_servers_has_one_winner").await else {
            return;
        };
        let main = board("main");
        let lead = member_of_kind(
            &*p.store_a,
            &main,
            "lead",
            PrincipalKind::Human,
            Role::Member,
        )
        .await;
        let mut workers = Vec::new();
        for i in 0..8 {
            workers.push(
                member_of_kind(
                    &*p.store_a,
                    &main,
                    &format!("w{i}"),
                    PrincipalKind::Human,
                    Role::Member,
                )
                .await,
            );
        }
        for round in 0..5 {
            let task = one_task(&p.a, &lead, &format!("round {round}")).await;
            let claims = workers.iter().enumerate().map(|(i, token)| {
                let app = if i % 2 == 0 { p.a.clone() } else { p.b.clone() };
                let token = token.clone();
                tokio::spawn(async move { claim(&app, &token, json!({})).await })
            });
            let mut winners = Vec::new();
            for handle in claims.collect::<Vec<_>>() {
                let reply = handle.await.unwrap();
                assert_eq!(reply.status, axum::http::StatusCode::OK, "{}", reply.body);
                if !reply.json()["task"].is_null() {
                    winners.push(reply.json()["task"].clone());
                }
            }
            assert_eq!(winners.len(), 1, "round {round}: {winners:?}");
            assert_eq!(winners[0]["id"], task["id"]);
            assert_eq!(winners[0]["claim_epoch"], 1);
        }
    }
}
