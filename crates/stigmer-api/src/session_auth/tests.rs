use super::*;
use axum::http::HeaderValue;
use stigmer_core::{
    generate_secret, generate_session_secret, BoardId, Principal, PrincipalKind, Role, SecretKind,
};
use stigmer_store::{NewCredential, SecurityEvent, SecurityEventKind};
use stigmer_store_sqlite::SqliteStore;

const NOW: i64 = 1_800_000_000_000;

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.append(*name, HeaderValue::from_str(value).unwrap());
    }
    map
}

fn row(kind: SecurityEventKind) -> SecurityEvent {
    SecurityEvent {
        at_ms: NOW,
        kind,
        board: None,
        principal: None,
        detail: String::new(),
    }
}

fn cookie_session() -> CookieSession {
    CookieSession {
        id: SessionId::new("0123456789abcdef").unwrap(),
        csrf: csrf_token("the-secret"),
        expires_at_ms: NOW,
        credential_id: stigmer_core::TokenId::new("fedcba9876543210").unwrap(),
        last_seen_ms: NOW,
    }
}

#[test]
fn the_session_cookie_is_found_among_others_and_across_header_lines() {
    let found = |pairs: &[(&'static str, &str)]| session_cookie(&headers(pairs)).map(str::to_owned);
    assert_eq!(found(&[]), None);
    assert_eq!(found(&[("cookie", "theme=dark")]), None);
    assert_eq!(
        found(&[("cookie", "theme=dark; __Host-stigmer_session=abc ; x=1")]),
        Some("abc".to_owned())
    );
    assert_eq!(
        found(&[
            ("cookie", "theme=dark"),
            ("cookie", "__Host-stigmer_session=abc")
        ]),
        Some("abc".to_owned())
    );
    assert_eq!(
        found(&[("cookie", "__Host-stigmer_session=")]),
        Some(String::new())
    );
    // A cookie whose name only starts with ours is someone else's.
    assert_eq!(found(&[("cookie", "__Host-stigmer_session2=abc")]), None);
    // The unprefixed name, which any sibling subdomain could set, is not ours.
    assert_eq!(found(&[("cookie", "stigmer_session=abc")]), None);
}

#[test]
fn the_request_token_is_derived_from_the_secret_and_versioned() {
    // sha256("stigmer-csrf-v1:abc"), base64url without padding.
    let expected = URL_SAFE_NO_PAD.encode(hash_secret("stigmer-csrf-v1:abc"));
    assert_eq!(csrf_token("abc"), expected);
    assert_eq!(csrf_token("abc").len(), 43);
    assert_ne!(csrf_token("abc"), csrf_token("abd"));
    assert_ne!(
        csrf_token("abc"),
        URL_SAFE_NO_PAD.encode(hash_secret("abc"))
    );
}

#[test]
fn an_unknown_session_never_matches_even_the_dummy_hash() {
    assert!(!secret_matches(None, "anything"));
    let s = generate_session_secret().unwrap();
    let (_, secret) = parse_session_secret(&s.full).unwrap();
    let session = Session {
        id: s.id,
        secret_hash: s.hash,
        credential_id: stigmer_core::TokenId::new("0123456789abcdef").unwrap(),
        created_at_ms: NOW,
        expires_at_ms: NOW + 1,
        last_seen_ms: NOW,
        revoked_at_ms: None,
    };
    assert!(secret_matches(Some(&session), &secret));
    assert!(!secret_matches(Some(&session), "wrong"));
}

#[test]
fn an_unknown_session_costs_exactly_one_comparison_against_the_fixed_hash() {
    let mut seen: Vec<(String, [u8; 32])> = Vec::new();
    let matched = secret_matches_with(None, "a-secret", |secret, hash| {
        seen.push((secret.to_owned(), *hash));
        true
    });
    assert!(
        !matched,
        "even a comparison that says yes cannot admit an unknown id"
    );
    assert_eq!(seen, vec![("a-secret".to_owned(), UNKNOWN_SESSION_HASH)]);

    // A known session: one comparison, against its own hash.
    let s = generate_session_secret().unwrap();
    let session = Session {
        id: s.id,
        secret_hash: s.hash,
        credential_id: stigmer_core::TokenId::new("0123456789abcdef").unwrap(),
        created_at_ms: NOW,
        expires_at_ms: NOW + 1,
        last_seen_ms: NOW,
        revoked_at_ms: None,
    };
    let mut seen: Vec<[u8; 32]> = Vec::new();
    let matched = secret_matches_with(Some(&session), "other", |_, hash| {
        seen.push(*hash);
        false
    });
    assert!(!matched);
    assert_eq!(seen, vec![s.hash]);
}

#[test]
fn cookie_requests_need_a_matching_origin_and_writes_the_request_token() {
    let session = cookie_session();
    let token = session.csrf.clone();
    let check = |method: Method, pairs: &[(&'static str, &str)]| {
        check_cookie_request(&method, &headers(pairs), &session).is_ok()
    };
    assert!(check(Method::GET, &[]));
    assert!(check(
        Method::HEAD,
        &[("host", "a.example"), ("origin", "http://a.example")]
    ));
    for method in [Method::GET, Method::HEAD] {
        assert!(
            !check(
                method.clone(),
                &[("host", "a.example"), ("origin", "http://b.example")]
            ),
            "{method}"
        );
    }
    assert!(!check(Method::POST, &[]));
    assert!(!check(Method::DELETE, &[(CSRF_HEADER, "wrong")]));
    assert!(check(Method::POST, &[(CSRF_HEADER, &token)]));
    assert!(check(
        Method::POST,
        &[
            (CSRF_HEADER, &token),
            ("host", "Board.Example:8443"),
            ("origin", "https://board.example:8443")
        ]
    ));
    for origin in [
        "https://board.example",
        "https://other.example:8443",
        "null",
        "board.example:8443",
    ] {
        assert!(
            !check(
                Method::POST,
                &[
                    (CSRF_HEADER, &token),
                    ("host", "board.example:8443"),
                    ("origin", origin)
                ]
            ),
            "{origin}"
        );
    }
    // An Origin with no Host to compare it to is refused.
    assert!(!check(
        Method::PUT,
        &[(CSRF_HEADER, &token), ("origin", "https://board.example")]
    ));
}

#[test]
fn debug_redacts_the_request_token() {
    let session = cookie_session();
    let shown = format!("{session:?}");
    assert!(shown.contains("0123456789abcdef"), "{shown}");
    assert!(!shown.contains(&session.csrf));
}

/// The re-check a waiting request makes after every wake-up: the session, then its credential,
/// then its board.
#[tokio::test]
async fn a_waiting_cookie_request_is_rechecked_against_its_session_and_board() {
    let store = SqliteStore::open_memory().await.unwrap();
    let config = ApiConfig::network();
    let team = BoardId::new("team").unwrap();
    store
        .create_board(&team, None, row(SecurityEventKind::BoardCreated))
        .await
        .unwrap();
    let alice = Principal::new("alice").unwrap();
    store
        .add_member(&team, &alice, PrincipalKind::Human, Role::Member, NOW)
        .await
        .unwrap();
    let token = generate_secret(SecretKind::Token).unwrap();
    let credential = NewCredential {
        id: token.id.clone(),
        secret_hash: token.hash,
        scope: CredentialScope::Board(team.clone()),
        principal: alice,
        expires_at_ms: NOW + 1_000_000,
    };
    store
        .create_credential(credential, row(SecurityEventKind::MemberTokenIssued))
        .await
        .unwrap();
    let start = |s: &stigmer_core::NewSessionSecret| Session {
        id: s.id.clone(),
        secret_hash: s.hash,
        credential_id: token.id.clone(),
        created_at_ms: NOW,
        expires_at_ms: NOW + 1_000_000,
        last_seen_ms: NOW,
        revoked_at_ms: None,
    };
    let (one, two) = (
        generate_session_secret().unwrap(),
        generate_session_secret().unwrap(),
    );
    for s in [&one, &two] {
        store
            .create_session(start(s), row(SecurityEventKind::SessionStarted))
            .await
            .unwrap();
    }
    let who = session_caller(&store, &config, &one.full, NOW)
        .await
        .unwrap()
        .unwrap()
        .0;
    let still = |id| still_signed_in(&store, &config, &who, Some(id), NOW + 1);
    assert!(still(&one.id).await.unwrap());
    // Idle past the limit.
    let idle = millis(config.session_idle);
    assert!(
        !still_signed_in(&store, &config, &who, Some(&one.id), NOW + idle)
            .await
            .unwrap()
    );
    store
        .revoke_session(&one.id, row(SecurityEventKind::SessionEnded))
        .await
        .unwrap();
    assert!(!still(&one.id).await.unwrap(), "revoked session");
    assert!(still(&two.id).await.unwrap());
    store
        .archive_board(&team, row(SecurityEventKind::BoardArchived))
        .await
        .unwrap();
    assert!(!still(&two.id).await.unwrap(), "archived board");
    // A bearer request (no session) keeps the bearer rule, which does not look at the board.
    assert!(still_signed_in(&store, &config, &who, None, NOW + 1)
        .await
        .unwrap());
}
