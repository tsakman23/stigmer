use super::*;
use axum::http::HeaderValue;

fn with_auth(value: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, HeaderValue::from_str(value).unwrap());
    headers
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn xff(lines: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for line in lines {
        headers.append("x-forwarded-for", HeaderValue::from_str(line).unwrap());
    }
    headers
}

#[test]
fn client_source_believes_forwarding_only_from_trusted_proxies() {
    let trusted: Vec<IpNet> = vec!["10.0.0.0/8".parse().unwrap()];
    let at =
        |peer: Option<&str>, lines: &[&str]| client_source(peer.map(ip), &xff(lines), &trusted);
    let src = |s: &str| Source::Ip(ip(s));
    assert_eq!(at(None, &["192.0.2.1"]), Source::Unknown);
    assert_eq!(
        at(Some("198.51.100.1"), &["192.0.2.1"]),
        src("198.51.100.1")
    );
    assert_eq!(at(Some("10.0.0.1"), &[]), src("10.0.0.1"));
    assert_eq!(at(Some("10.0.0.1"), &["192.0.2.1"]), src("192.0.2.1"));
    assert_eq!(
        at(Some("10.0.0.1"), &["203.0.113.9, 192.0.2.1, 10.0.0.2"]),
        src("192.0.2.1")
    );
    // Several header lines are one list, in order.
    assert_eq!(
        at(Some("10.0.0.1"), &["203.0.113.9, 192.0.2.1", "10.0.0.2"]),
        src("192.0.2.1")
    );
    // Every hop trusted: the leftmost is as far as the walk can see.
    assert_eq!(
        at(Some("10.0.0.1"), &["10.0.0.3, 10.0.0.2"]),
        src("10.0.0.3")
    );
    // Garbage stops the walk at the last trusted hop.
    assert_eq!(
        at(Some("10.0.0.1"), &["192.0.2.1, nonsense"]),
        src("10.0.0.1")
    );
    assert_eq!(
        at(Some("10.0.0.1"), &["192.0.2.1, unknown, 10.0.0.2"]),
        src("10.0.0.2")
    );
    // IPv4-mapped peers are the IPv4 address.
    assert_eq!(at(Some("::ffff:198.51.100.1"), &[]), src("198.51.100.1"));
    assert_eq!(
        at(Some("::ffff:10.0.0.1"), &["192.0.2.1"]),
        src("192.0.2.1")
    );
}

#[test]
fn security_events_name_the_source_and_token_id_only() {
    let id = TokenId::new("0123456789abcdef").unwrap();
    let failed = auth_failed_event(5, Source::Ip(ip("192.0.2.1")), Some(&id));
    assert_eq!(failed.kind, SecurityEventKind::AuthFailed);
    assert_eq!(failed.detail, "source=192.0.2.1 token=0123456789abcdef");
    assert_eq!(failed.at_ms, 5);
    let anonymous = auth_failed_event(5, Source::Unknown, None);
    assert_eq!(anonymous.detail, "source=unknown");
    let limited = rate_limited_event(6, Source::Ip(ip("::1")));
    assert_eq!(limited.kind, SecurityEventKind::RateLimited);
    assert_eq!(limited.detail, "source=::1");
}

#[test]
fn bearer_accepts_any_case_scheme_and_refuses_others() {
    assert_eq!(bearer(&with_auth("Bearer abc")), Some("abc"));
    assert_eq!(bearer(&with_auth("bearer  abc ")), Some("abc"));
    assert_eq!(bearer(&with_auth("BEARER abc")), Some("abc"));
    assert_eq!(bearer(&with_auth("Basic abc")), None);
    assert_eq!(bearer(&with_auth("Bearer")), None);
    assert_eq!(bearer(&with_auth("Bearer ")), None);
    assert_eq!(bearer(&HeaderMap::new()), None);
}

#[test]
fn failed_stamps_are_reported_once_a_minute_with_their_count_and_kind_only() {
    let failures = StampFailures::new();
    let backend = StoreError::Backend("connection refused to db.internal".into());
    let first = failures
        .record(&backend, 1_000)
        .expect("the first failure is reported");
    assert_eq!(
        first,
        "recording last use failed (storage error); 1 failed since the last report; the requests were served"
    );
    for at in [1_000, 30_000, 60_999] {
        assert_eq!(
            failures.record(&backend, at),
            None,
            "within the minute, at {at}"
        );
    }
    let gone = StoreError::NotFound {
        entity: stigmer_store::Entity::Credential,
        id: "7d04445394030011".into(),
    };
    let next = failures.record(&gone, 61_000).expect("a minute later");
    assert_eq!(
        next,
        "recording last use failed (credential not found); 4 failed since the last report; the requests were served"
    );
    assert!(
        !next.contains("7d04445394030011"),
        "no credential id: {next}"
    );
    assert_eq!(failures.record(&backend, 61_001), None);
    // A clock that steps back reports at once, so the step cannot hide an outage...
    assert_eq!(
        failures.record(&backend, 0).as_deref(),
        Some("recording last use failed (storage error); 2 failed since the last report; the requests were served")
    );
    // ...and the minute then counts from the new time.
    assert_eq!(failures.record(&backend, 59_999), None);
    assert!(failures.record(&backend, 60_000).is_some());
}
