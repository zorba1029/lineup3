//! SessionStore 단위(Redis 통합) 테스트. MySQL 불필요.
//! 실행: cargo test --test session_store  (docker compose up -d redis 필요)

use std::sync::Arc;
use linenb_backend::auth::session::{RotateOutcome, SessionStore};

async fn store() -> SessionStore {
    let url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into());
    let client = redis::Client::open(url.as_str()).unwrap();
    let conn = redis::aio::ConnectionManager::new(client).await.unwrap();
    SessionStore::new(conn, Arc::new(format!("test:{}:", uuid::Uuid::new_v4())))
}

#[tokio::test]
async fn create_then_rotate_ok_then_old_jti_is_reused() {
    let s = store().await;
    s.create(1, "sid1", "r1", "a1", "UA", 60).await.unwrap();
    // 정상 rotation
    let out = s.rotate("sid1", "r1", "r2", "a2", 60).await.unwrap();
    assert!(matches!(out, RotateOutcome::Ok));
    // 옛 jti 재사용 → Reused
    let out = s.rotate("sid1", "r1", "r3", "a3", 60).await.unwrap();
    assert!(matches!(out, RotateOutcome::Reused));
    // 없는 세션 → Gone
    let out = s.rotate("nope", "r1", "r4", "a4", 60).await.unwrap();
    assert!(matches!(out, RotateOutcome::Gone));
}

#[tokio::test]
async fn revoke_returns_access_jti_and_removes_session() {
    let s = store().await;
    s.create(2, "sid2", "r1", "a1", "UA", 60).await.unwrap();
    let revoked = s.revoke("sid2").await.unwrap().unwrap();
    assert_eq!(revoked.cur_access_jti, "a1");
    assert!(s.revoke("sid2").await.unwrap().is_none()); // 멱등
    assert!(s.list(2).await.unwrap().is_empty());
}

#[tokio::test]
async fn list_and_owner_and_revoke_all() {
    let s = store().await;
    s.create(3, "sa", "r1", "a1", "iPhone", 60).await.unwrap();
    s.create(3, "sb", "r2", "a2", "Mac", 60).await.unwrap();
    assert_eq!(s.list(3).await.unwrap().len(), 2);
    assert_eq!(s.owner_of("sa").await.unwrap(), Some(3));
    s.revoke_all(3, 60).await.unwrap();
    assert!(s.list(3).await.unwrap().is_empty());
    // watermark: revoke_all 이전 iat는 거부
    let past = chrono::Utc::now().timestamp() - 10;
    assert!(s.is_access_denied("whatever", 3, past).await.unwrap());
}

#[tokio::test]
async fn revoke_with_corrupt_user_id_returns_none_and_cleans_hash() {
    let url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into());
    let client = redis::Client::open(url.as_str()).unwrap();
    let mut conn = redis::aio::ConnectionManager::new(client).await.unwrap();
    let prefix = format!("test:{}:", uuid::Uuid::new_v4());
    let store = SessionStore::new(conn.clone(), Arc::new(prefix.clone()));
    // 손상 해시 직접 작성 (user_id가 숫자가 아님)
    redis::pipe()
        .hset_multiple(
            format!("{prefix}sess:corrupt"),
            &[
                ("user_id", "not-a-number"),
                ("cur_refresh_jti", "r"),
                ("cur_access_jti", "a"),
            ],
        )
        .query_async::<()>(&mut conn)
        .await
        .unwrap();
    assert!(store.revoke("corrupt").await.unwrap().is_none());
    // 해시가 정리됐는지
    let exists: bool = redis::cmd("EXISTS")
        .arg(format!("{prefix}sess:corrupt"))
        .query_async(&mut conn)
        .await
        .unwrap();
    assert!(!exists);
}

#[tokio::test]
async fn deny_access_blocks_jti() {
    let s = store().await;
    assert!(!s.is_access_denied("j1", 9, chrono::Utc::now().timestamp()).await.unwrap());
    s.deny_access("j1", 60).await.unwrap();
    assert!(s.is_access_denied("j1", 9, chrono::Utc::now().timestamp()).await.unwrap());
}
