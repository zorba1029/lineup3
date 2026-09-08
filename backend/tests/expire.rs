//! expire 태스크 1회 실행(`run_once`) 통합 테스트.
//! 실행: `DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test --test expire`

use linenb_backend::tasks::expire::run_once;
use sqlx::MySqlPool;

async fn seed_user(pool: &MySqlPool) -> u64 {
    sqlx::query(
        "INSERT INTO users (username, password_hash, name, dong, unit, line_no, phone) \
         VALUES ('u1', 'x', '사용자', '101동', '101호', '01', '010-0000-0000')",
    )
    .execute(pool)
    .await
    .unwrap()
    .last_insert_id()
}

/// (status, expires_at 오프셋 시간) 으로 요청 1건 삽입 → id
async fn seed_request(pool: &MySqlPool, user_id: u64, status: &str, hours_from_now: i64) -> u64 {
    sqlx::query(
        "INSERT INTO requests (user_id, name, category, description, status, expires_at) \
         VALUES (?, '물건', '공구', '설명', ?, DATE_ADD(NOW(), INTERVAL ? HOUR))",
    )
    .bind(user_id)
    .bind(status)
    .bind(hours_from_now)
    .execute(pool)
    .await
    .unwrap()
    .last_insert_id()
}

async fn status_of(pool: &MySqlPool, id: u64) -> String {
    sqlx::query_scalar("SELECT status FROM requests WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn run_once_expires_only_stale_open_requests(pool: MySqlPool) {
    let uid = seed_user(&pool).await;
    let stale_open = seed_request(&pool, uid, "open", -1).await;
    let fresh_open = seed_request(&pool, uid, "open", 1).await;
    let stale_matched = seed_request(&pool, uid, "matched", -1).await;

    let affected = run_once(&pool).await.unwrap();

    assert_eq!(affected, 1, "만료된 open 요청 1건만 처리");
    assert_eq!(status_of(&pool, stale_open).await, "expired");
    assert_eq!(status_of(&pool, fresh_open).await, "open");
    assert_eq!(status_of(&pool, stale_matched).await, "matched");
}

#[sqlx::test(migrations = "./migrations")]
async fn run_once_is_idempotent(pool: MySqlPool) {
    let uid = seed_user(&pool).await;
    seed_request(&pool, uid, "open", -1).await;

    assert_eq!(run_once(&pool).await.unwrap(), 1);
    assert_eq!(
        run_once(&pool).await.unwrap(),
        0,
        "두 번째 실행은 아무것도 바꾸지 않음"
    );
}
