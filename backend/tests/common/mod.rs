//! 통합 테스트 공통 헬퍼.
//!
//! `#[sqlx::test]` 매크로가 fresh DB를 만들고 migrations 적용 후 MySqlPool을 주입.
//! 실행에는 root 권한의 DATABASE_URL이 필요 (CREATE/DROP DATABASE):
//!   DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test
//!
//! .env가 있으면 dotenvy가 로드함.

#![allow(dead_code)] // 헬퍼는 일부 파일에서만 쓰일 수 있음

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode};
use axum::Router;
use linenb_backend::{build_app, AppState};
use serde_json::{json, Value};
use sqlx::MySqlPool;
use tower::ServiceExt;

/// 테스트용 axum app + state. JWT 시크릿 고정, Redis는 로컬 6379 + 테스트별 랜덤 prefix.
pub async fn test_app(pool: MySqlPool) -> Router {
    let redis_url =
        std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into());
    let client = redis::Client::open(redis_url.as_str()).expect("redis url");
    let redis = redis::aio::ConnectionManager::new(client)
        .await
        .expect("redis connect (docker compose up -d redis 필요)");
    let state = AppState {
        db: pool,
        jwt_secret: Arc::new(b"test-secret-32bytes-of-something!!!!".to_vec()),
        jwt_access_ttl_sec: 900,
        jwt_refresh_ttl_sec: 3600,
        redis,
        redis_prefix: Arc::new(format!("test:{}:", uuid::Uuid::new_v4())),
        cookie_secure: false,
        cookie_domain: None,
    };
    build_app(state, HeaderValue::from_static("http://test.local"))
}

/// HTTP 호출. 응답 status + JSON body 반환. body가 없으면 Value::Null.
pub async fn call(
    app: &Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        builder = builder.header("Authorization", format!("Bearer {t}"));
    }
    let req = match body {
        Some(b) => builder
            .header("Content-Type", "application/json")
            .body(Body::from(serde_json::to_vec(b).unwrap()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, json)
}

/// 기본 라인(101동 01라인)에 사용자 등록 + access token 반환. setup용.
pub async fn signup_default(app: &Router, username: &str, unit: &str) -> String {
    let body = json!({
        "username": username,
        "password": "test1234",
        "name": username,
        "dong": "101동",
        "unit": unit,
        "phone": format!("010-0000-{:04}", username.bytes().map(|b| b as u32).sum::<u32>() % 10000),
    });
    let (status, json) = call(app, Method::POST, "/api/v1/auth/signup", None, Some(&body)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "signup '{username}' failed: {json}"
    );
    json["accessToken"].as_str().unwrap().to_string()
}

/// 이미 가입된 사용자로 로그인해서 새 토큰을 얻음. signup_default와 같은 비밀번호 가정.
pub async fn login_default(app: &Router, username: &str) -> String {
    let body = json!({ "username": username, "password": "test1234" });
    let (status, json) = call(app, Method::POST, "/api/v1/auth/login", None, Some(&body)).await;
    assert_eq!(status, StatusCode::OK, "login '{username}' failed: {json}");
    json["accessToken"].as_str().unwrap().to_string()
}

/// 다른 라인(`line_no`)에 사용자 등록.
pub async fn signup_other_line(
    app: &Router,
    username: &str,
    dong: &str,
    unit: &str,
) -> String {
    let body = json!({
        "username": username,
        "password": "test1234",
        "name": username,
        "dong": dong,
        "unit": unit,
        "phone": "010-9999-9999",
    });
    let (status, json) = call(app, Method::POST, "/api/v1/auth/signup", None, Some(&body)).await;
    assert_eq!(status, StatusCode::OK, "signup other line failed: {json}");
    json["accessToken"].as_str().unwrap().to_string()
}

/// call + 응답 헤더 반환 + Cookie 헤더 전송 지원.
pub async fn call_full(
    app: &Router, method: Method, path: &str,
    token: Option<&str>, cookie: Option<&str>, body: Option<&Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        builder = builder.header("Authorization", format!("Bearer {t}"));
    }
    if let Some(c) = cookie {
        builder = builder.header("Cookie", c);
    }
    let req = match body {
        Some(b) => builder
            .header("Content-Type", "application/json")
            .body(Body::from(serde_json::to_vec(b).unwrap()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let json: Value = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap_or(Value::Null) };
    (status, headers, json)
}

/// Set-Cookie 헤더에서 refresh_token 쿠키의 "name=value" 부분 추출.
pub fn set_cookie_value(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|s| s.starts_with("refresh_token="))
        .and_then(|s| s.split(';').next())
        .map(|s| s.to_string())
}

/// 기존 가입자로 로그인해 (access, refresh 쿠키) 반환.
pub async fn login_with_cookie(app: &Router, username: &str) -> (String, String) {
    let body = json!({ "username": username, "password": "test1234" });
    let (status, headers, json) =
        call_full(app, Method::POST, "/api/v1/auth/login", None, None, Some(&body)).await;
    assert_eq!(status, StatusCode::OK, "login '{username}' failed: {json}");
    let access = json["accessToken"].as_str().unwrap().to_string();
    let cookie = set_cookie_value(&headers).expect("login Set-Cookie 없음");
    (access, cookie)
}

/// signup 후 (access, refresh 쿠키) 반환.
pub async fn signup_with_cookie(app: &Router, username: &str, unit: &str) -> (String, String) {
    let body = json!({
        "username": username, "password": "test1234", "name": username,
        "dong": "101동", "unit": unit,
        "phone": format!("010-0000-{:04}", username.bytes().map(|b| b as u32).sum::<u32>() % 10000),
    });
    let (status, headers, json) =
        call_full(app, Method::POST, "/api/v1/auth/signup", None, None, Some(&body)).await;
    assert_eq!(status, StatusCode::OK, "signup '{username}' failed: {json}");
    let access = json["accessToken"].as_str().unwrap().to_string();
    let cookie = set_cookie_value(&headers).expect("refresh Set-Cookie 없음");
    (access, cookie)
}
