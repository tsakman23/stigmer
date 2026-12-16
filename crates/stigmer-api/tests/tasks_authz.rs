//! Who may use the task routes: roles and kinds in network mode, the instance credential, no
//! credential, browser sessions with and without the request token, and local mode.

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use stigmer_api::{router, AllowAll, ApiConfig};
use stigmer_core::{PrincipalKind, Role};
use stigmer_store::IdentityStore;
use stigmer_store_sqlite::SqliteStore;
use tokio::sync::watch;

/// Every task route, as (method, uri, body), on a task `id` of board `main`.
fn task_routes(id: &str) -> Vec<(Method, String, Option<Value>)> {
    let on = |verb: &str| format!("/v1/boards/main/tasks/{id}/{verb}");
    vec![
        (
            Method::POST,
            tasks_uri("main"),
            Some(json!({"tasks": [{"channel": "eng", "text": "t"}]})),
        ),
        (Method::GET, tasks_uri("main"), None),
        (Method::GET, format!("/v1/boards/main/tasks/{id}"), None),
        (
            Method::POST,
            "/v1/boards/main/tasks/claim".to_owned(),
            Some(json!({})),
        ),
        (Method::POST, on("heartbeat"), Some(json!({"epoch": 1}))),
        (Method::POST, on("complete"), Some(json!({"epoch": 1}))),
        (Method::POST, on("fail"), Some(json!({"epoch": 1}))),
        (
            Method::POST,
            on("block"),
            Some(json!({"epoch": 1, "reason": "needs_input"})),
        ),
        (Method::POST, on("release"), Some(json!({"epoch": 1}))),
        (Method::POST, on("unblock"), Some(json!({}))),
        (Method::POST, on("assign"), Some(json!({"to": null}))),
        (Method::POST, on("cancel"), Some(json!({}))),
    ]
}

async fn call(
    net: &Net,
    token: Option<&str>,
    (method, uri, body): &(Method, String, Option<Value>),
) -> Reply {
    send(&net.app, request(method.clone(), uri, token, body.as_ref())).await
}

#[tokio::test]
async fn the_instance_credential_a_stranger_and_no_credential_get_no_task_data() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let id = one_task(&net.app, &ann, "t").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let root = instance_token(&net.store).await;
    let stranger = team_member(&net, "zed").await;
    for route in task_routes(&id) {
        assert_refused(
            &call(&net, Some(&root), &route).await,
            StatusCode::FORBIDDEN,
            "forbidden",
        );
        let none = call(&net, None, &route).await;
        assert_eq!(
            (none.status, none.body.as_str()),
            (StatusCode::UNAUTHORIZED, UNAUTHORIZED_BODY)
        );
        let other = call(&net, Some(&stranger), &route).await;
        assert_eq!(
            other.json()["error"]["message"],
            "no such board",
            "{} {}",
            route.1,
            other.body
        );
    }
}

#[tokio::test]
async fn a_bridge_creates_and_reads_but_never_claims_or_unblocks() {
    let net = network().await;
    let bridge = member_token(&net.store, &board("main"), "intake", Role::Bridge).await;
    let id = one_task(&net.app, &bridge, "from outside").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for route in task_routes(&id) {
        let reply = call(&net, Some(&bridge), &route).await;
        let verb = route.1.rsplit('/').next().unwrap_or_default().to_owned();
        let refused = ["claim", "heartbeat", "complete", "fail", "block", "release"];
        if refused.contains(&verb.as_str()) {
            assert_refused(&reply, StatusCode::FORBIDDEN, "forbidden");
        } else if verb == "unblock" {
            // Not blocked: the state answers first; a blocked task is below.
            assert_refused(&reply, StatusCode::CONFLICT, "wrong_state");
        } else {
            assert!(reply.status.is_success(), "{verb}: {}", reply.body);
        }
    }
    let created = one_task(&net.app, &bridge, "intake").await;
    assert_eq!(created["creator_kind"], "bridge");
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let held = claim(&net.app, &ann, json!({})).await.json()["task"].clone();
    assert_eq!(held["creator"], "intake");
    let blocked = act(
        &net.app,
        &ann,
        &held["id"],
        "block",
        json!({"epoch": 1, "reason": "needs_input"}),
    )
    .await;
    assert_eq!(blocked.json()["state"], "blocked", "{}", blocked.body);
    // Even its own task's question: bridges never unblock.
    let unblock = act(&net.app, &bridge, &held["id"], "unblock", json!({})).await;
    assert_refused(&unblock, StatusCode::FORBIDDEN, "forbidden");
}

#[tokio::test]
async fn only_a_person_clears_an_approval_block() {
    let net = network().await;
    let main = board("main");
    let lead = member_of_kind(
        &*net.store,
        &main,
        "lead",
        PrincipalKind::Agent,
        Role::Admin,
    )
    .await;
    let worker = member_of_kind(
        &*net.store,
        &main,
        "worker",
        PrincipalKind::Agent,
        Role::Member,
    )
    .await;
    let ann = member_token(&net.store, &main, "ann", Role::Member).await;
    let task = one_task(&net.app, &lead, "deploy").await;
    let id = &task["id"];
    assert_eq!(
        claim(&net.app, &worker, json!({})).await.json()["task"]["id"],
        *id
    );
    let blocked = act(
        &net.app,
        &worker,
        id,
        "block",
        json!({"epoch": 1, "reason": "awaiting_approval", "note": "may I?"}),
    )
    .await;
    assert_eq!(
        blocked.json()["block_reason"],
        "awaiting_approval",
        "{}",
        blocked.body
    );
    // Not the agent admin who created it, not the agent who asked.
    for agent in [&lead, &worker] {
        let refused = act(&net.app, agent, id, "unblock", json!({})).await;
        assert_refused(&refused, StatusCode::FORBIDDEN, "needs_human");
    }
    let cleared = act(&net.app, &ann, id, "unblock", json!({"note": "approved"})).await;
    assert_eq!(cleared.json()["state"], "ready", "{}", cleared.body);

    // A question is the creator's to answer, agent or not.
    assert_eq!(
        claim(&net.app, &worker, json!({})).await.json()["task"]["claim_epoch"],
        2
    );
    act(
        &net.app,
        &worker,
        id,
        "block",
        json!({"epoch": 2, "reason": "needs_input"}),
    )
    .await;
    let answered = act(&net.app, &lead, id, "unblock", json!({})).await;
    assert_eq!(answered.json()["state"], "ready", "{}", answered.body);
}

#[tokio::test]
async fn an_admin_change_to_another_s_task_is_in_the_security_log() {
    let net = network().await;
    let main = board("main");
    let admin = member_token(&net.store, &main, "root-of-board", Role::Admin).await;
    let ann = member_token(&net.store, &main, "ann", Role::Member).await;
    let theirs = one_task(&net.app, &ann, "theirs").await;
    let mine = one_task(&net.app, &admin, "mine").await;
    assert_eq!(
        act(
            &net.app,
            &admin,
            &theirs["id"],
            "assign",
            json!({"to": "ann"})
        )
        .await
        .status,
        StatusCode::OK
    );
    assert_eq!(
        act(&net.app, &admin, &theirs["id"], "cancel", json!({}))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        act(&net.app, &admin, &mine["id"], "cancel", json!({}))
            .await
            .status,
        StatusCode::OK
    );
    let log = net.store.security_log(100).await.unwrap();
    let rows: Vec<_> = log
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                SecurityEventKind::TaskCancelled | SecurityEventKind::TaskReassigned
            )
        })
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let theirs_id = theirs["id"].as_str().unwrap();
    assert!(rows
        .iter()
        .all(|e| e.detail.contains(theirs_id) && e.principal.as_deref() == Some("root-of-board")));
    // A member cannot cancel what they did not create.
    let other = one_task(&net.app, &admin, "other").await;
    assert_refused(
        &act(&net.app, &ann, &other["id"], "cancel", json!({})).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );
}

#[tokio::test]
async fn a_browser_session_needs_its_request_token_for_task_writes() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let browser = sign_in(&net, &ann).await;
    let id = one_task(&net.app, &ann, "t").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (method, uri, body) in task_routes(&id) {
        let bare = with_cookie(
            request(method.clone(), &uri, None, body.as_ref()),
            &browser.cookie,
        );
        let reply = send(&net.app, bare).await;
        if method == Method::GET {
            assert_eq!(reply.status, StatusCode::OK, "{uri}: {}", reply.body);
            continue;
        }
        assert_refused(&reply, StatusCode::FORBIDDEN, "forbidden");
        assert_eq!(
            reply.json()["error"]["message"],
            "missing or wrong request token"
        );
    }
    let req = with_cookie(
        request(
            Method::POST,
            &tasks_uri("main"),
            None,
            Some(&json!({"tasks": [{"channel": "eng", "text": "b"}]})),
        ),
        &browser.cookie,
    );
    let reply = send(&net.app, with_header(req, "x-stigmer-csrf", &browser.csrf)).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
}

async fn local() -> (axum::Router, Arc<SqliteStore>, watch::Sender<bool>) {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let (tx, rx) = watch::channel(false);
    (
        router(Arc::clone(&store), AllowAll, rx, ApiConfig::local()),
        store,
        tx,
    )
}

fn local_req(
    method: Method,
    uri: &str,
    as_: Option<&str>,
    body: Option<&Value>,
) -> axum::http::Request<axum::body::Body> {
    let req = request(method, uri, None, body);
    match as_ {
        Some(name) => with_header(req, "x-stigmer-as", name),
        None => req,
    }
}

#[tokio::test]
async fn local_mode_treats_the_named_caller_as_a_person_and_admin() {
    let (app, store, _tx) = local().await;
    assert_eq!(store.mode().await.unwrap(), stigmer_store::Mode::Local);
    let body = json!({"tasks": [{"channel": "eng", "text": "t", "for": "anyone-at-all"}]});
    let nameless = send(
        &app,
        local_req(Method::POST, &tasks_uri("main"), None, Some(&body)),
    )
    .await;
    assert_refused(&nameless, StatusCode::BAD_REQUEST, "invalid_input");
    let body = json!({"tasks": [{"channel": "eng", "text": "t"}]});
    let created = send(
        &app,
        local_req(Method::POST, &tasks_uri("main"), Some("lead"), Some(&body)),
    )
    .await;
    let task = created.json()["tasks"][0].clone();
    assert_eq!(
        (task["creator"].as_str(), task["creator_kind"].as_str()),
        (Some("lead"), Some("human"))
    );
    let id = task["id"].as_str().unwrap().to_owned();
    let claimed = send(
        &app,
        local_req(
            Method::POST,
            "/v1/boards/main/tasks/claim",
            Some("bot"),
            None,
        ),
    )
    .await;
    assert_eq!(
        claimed.json()["task"]["claimed_by"],
        "bot",
        "{}",
        claimed.body
    );
    let block = json!({"epoch": 1, "reason": "awaiting_approval"});
    let uri = |verb: &str| format!("/v1/boards/main/tasks/{id}/{verb}");
    send(
        &app,
        local_req(Method::POST, &uri("block"), Some("bot"), Some(&block)),
    )
    .await;
    // Advisory in local mode: any named caller counts as a person (ADR 0023, amendments).
    let cleared = send(
        &app,
        local_req(Method::POST, &uri("unblock"), Some("bot"), Some(&json!({}))),
    )
    .await;
    assert_eq!(cleared.json()["state"], "ready", "{}", cleared.body);
    let read = send(
        &app,
        local_req(
            Method::GET,
            &format!("/v1/boards/main/tasks/{id}"),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(read.status, StatusCode::OK);
    assert!(
        store
            .security_log(100)
            .await
            .unwrap()
            .iter()
            .all(|e| !e.detail.contains(&id)),
        "no audit rows in local mode"
    );
}
