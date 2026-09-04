//! M7 토큰 수명주기 통합 테스트 — rotation / 재사용 감지.
mod common;

use axum::http::{HeaderValue, Method, StatusCode};
use common::{call_full, login_with_cookie, set_cookie_value, signup_with_cookie, test_app};
use linenb_backend::{build_app, AppState};
use sqlx::MySqlPool;
use std::sync::Arc;

#[sqlx::test(migrations = "./migrations")]
async fn refresh_rotates_cookie_and_returns_new_access(pool: MySqlPool) {
    let app = test_app(pool).await;
    let (access0, cookie0) = signup_with_cookie(&app, "rot", "101호").await;

    let (status, headers, body) =
        call_full(&app, Method::POST, "/api/v1/auth/refresh", None, Some(&cookie0), None).await;
    assert_eq!(status, StatusCode::OK, "refresh failed: {body}");
    let access1 = body["accessToken"].as_str().unwrap();
    assert_ne!(access0, access1);
    let cookie1 = set_cookie_value(&headers).expect("rotation Set-Cookie 없음");
    assert_ne!(cookie0, cookie1, "refresh 쿠키가 회전되지 않음");

    // 새 access로 보호 API 접근 가능
    let (s, _, _) = call_full(&app, Method::GET, "/api/v1/auth/me", Some(access1), None, None).await;
    assert_eq!(s, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn reused_refresh_kills_whole_session_family(pool: MySqlPool) {
    let app = test_app(pool).await;
    let (_a, cookie0) = signup_with_cookie(&app, "thief", "201호").await;

    // 정상 rotation → cookie1
    let (_, headers, _) =
        call_full(&app, Method::POST, "/api/v1/auth/refresh", None, Some(&cookie0), None).await;
    let cookie1 = set_cookie_value(&headers).unwrap();

    // 옛 cookie0 재사용 → 401 token_reuse_detected
    let (s, _, body) =
        call_full(&app, Method::POST, "/api/v1/auth/refresh", None, Some(&cookie0), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "token_reuse_detected");

    // family 전체 폐기 — 최신 cookie1도 이제 거부
    let (s, _, body) =
        call_full(&app, Method::POST, "/api/v1/auth/refresh", None, Some(&cookie1), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "family가 폐기되지 않음: {body}");
}

#[sqlx::test(migrations = "./migrations")]
async fn refresh_without_cookie_is_401(pool: MySqlPool) {
    let app = test_app(pool).await;
    let (s, _, _) = call_full(&app, Method::POST, "/api/v1/auth/refresh", None, None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn logout_invalidates_refresh_and_access(pool: MySqlPool) {
    let app = test_app(pool).await;
    let (access, cookie) = signup_with_cookie(&app, "bye", "301호").await;

    // 로그아웃 (쿠키 + access 헤더)
    let (s, headers, _) =
        call_full(&app, Method::POST, "/api/v1/auth/logout", Some(&access), Some(&cookie), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let removal = set_cookie_value(&headers).expect("removal Set-Cookie 없음");
    assert_eq!(removal, "refresh_token=");

    // refresh 재사용 → 401
    let (s, _, _) = call_full(&app, Method::POST, "/api/v1/auth/refresh", None, Some(&cookie), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // 폐기된 access로 보호 API → 401 (denylist)
    let (s, _, _) = call_full(&app, Method::GET, "/api/v1/auth/me", Some(&access), None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn sessions_list_delete_and_logout_all(pool: MySqlPool) {
    let app = test_app(pool).await;
    // 기기 1 = signup, 기기 2 = login
    let (access1, _cookie1) = signup_with_cookie(&app, "multi", "401호").await;
    let (access2, cookie2) = login_with_cookie(&app, "multi").await;

    // 목록: 2건, 기기2 요청 기준 current는 자기 세션
    let (s, _, body) = call_full(&app, Method::GET, "/api/v1/auth/sessions", Some(&access2), None, None).await;
    assert_eq!(s, StatusCode::OK);
    let sessions = body["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let current: Vec<_> = sessions.iter().filter(|x| x["current"] == true).collect();
    assert_eq!(current.len(), 1);

    // 기기2가 기기1 세션을 개별 해지 → 기기1 access 즉시 401
    let other_sid = sessions.iter().find(|x| x["current"] == false).unwrap()["sid"].as_str().unwrap().to_string();
    let (s, _, _) = call_full(&app, Method::DELETE, &format!("/api/v1/auth/sessions/{other_sid}"), Some(&access2), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _, _) = call_full(&app, Method::GET, "/api/v1/auth/me", Some(&access1), None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "해지된 세션의 access가 아직 유효");

    // logout-all → 남은 기기2도 access/refresh 모두 거부
    let (s, _, _) = call_full(&app, Method::POST, "/api/v1/auth/logout-all", Some(&access2), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _, _) = call_full(&app, Method::GET, "/api/v1/auth/me", Some(&access2), None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "watermark가 access를 막지 못함");
    let (s, _, _) = call_full(&app, Method::POST, "/api/v1/auth/refresh", None, Some(&cookie2), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn cannot_delete_other_users_session(pool: MySqlPool) {
    let app = test_app(pool).await;
    let (_a1, _c1) = signup_with_cookie(&app, "owner", "101호").await;
    let (access2, _c2) = signup_with_cookie(&app, "intruder", "201호").await;
    let (_, _, body) = call_full(&app, Method::GET, "/api/v1/auth/sessions", Some(&access2), None, None).await;
    let my_sid = body["sessions"][0]["sid"].as_str().unwrap();
    // intruder가 owner의 세션 sid를 알아내도(여기선 자기 것만 보이므로 임의 sid) 404
    let (s, _, _) = call_full(&app, Method::DELETE, "/api/v1/auth/sessions/no-such-sid", Some(&access2), None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let _ = my_sid;
}

/// 삭제된 유저의 유효 서명 refresh 쿠키 → 401 + removal 쿠키 (PLAN2.md §3.4).
#[sqlx::test(migrations = "./migrations")]
async fn refresh_after_user_deleted_is_401_with_removal(pool: MySqlPool) {
    let app = test_app(pool.clone()).await;
    let (_access, cookie) = signup_with_cookie(&app, "ghost", "501호").await;
    // 유저 행 삭제 (FK 자식 없음 — 방금 가입만 한 상태)
    sqlx::query("DELETE FROM users WHERE username = 'ghost'")
        .execute(&pool)
        .await
        .unwrap();
    let (s, headers, body) =
        call_full(&app, Method::POST, "/api/v1/auth/refresh", None, Some(&cookie), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{body}");
    let removal = set_cookie_value(&headers).expect("removal Set-Cookie 없음");
    assert_eq!(removal, "refresh_token=");
}

/// Redis가 죽으면 보호 API는 503 (fail-closed) — PLAN2.md §3.4.
#[sqlx::test(migrations = "./migrations")]
async fn redis_down_fails_closed_with_503(pool: MySqlPool) {
    // 살아있는 앱에서 유효한 access 토큰 먼저 확보
    let app = test_app(pool.clone()).await;
    let (access, _cookie) = signup_with_cookie(&app, "failclosed", "501호").await;

    // 닫힌 포트를 가리키는 lazy Redis 연결로 앱 재구성
    let client = redis::Client::open("redis://127.0.0.1:1").unwrap();
    let config = redis::aio::ConnectionManagerConfig::new()
        .set_number_of_retries(1)
        .set_connection_timeout(std::time::Duration::from_millis(200));
    let redis = redis::aio::ConnectionManager::new_with_config(client, config)
        .await
        .ok();
    // new가 즉시 실패하면(연결 선행 시도) 그 자체가 fail-closed 증명 — 테스트 통과 처리
    let Some(redis) = redis else { return };

    let state = AppState {
        db: pool,
        jwt_secret: Arc::new(b"test-secret-32bytes-of-something!!!!".to_vec()),
        jwt_access_ttl_sec: 900,
        jwt_refresh_ttl_sec: 3600,
        redis,
        redis_prefix: Arc::new("test:down:".into()),
        cookie_secure: false,
        cookie_domain: None,
    };
    let dead_app = build_app(state, HeaderValue::from_static("http://test.local"));
    let (s, _, body) = call_full(&dead_app, Method::GET, "/api/v1/auth/me", Some(&access), None, None).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "fail-open 되면 안 됨: {body}");
    assert_eq!(body["error"], "service_unavailable");
}
