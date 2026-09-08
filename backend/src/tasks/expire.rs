//! 72h이 지난 open request를 expired로 마킹. PLAN.md §10.
//!
//! 두 가지 실행 방식:
//! - `spawn`: 서버 프로세스 안에서 60초 간격 루프 (로컬 개발 기본값)
//! - `run_once`: 1회 실행 후 반환 — `--bin expire`가 호출, k8s CronJob이 1분마다 띄움.
//!   서버를 여러 replica로 띄우면 `spawn` 루프가 replica 수만큼 중복되므로,
//!   k8s에서는 `EXPIRE_TASK=false`로 루프를 끄고 CronJob만 쓴다.

use std::time::Duration;

use sqlx::MySqlPool;

const TICK: Duration = Duration::from_secs(60);

/// 만료된 open 요청을 expired로 바꾸고, 바뀐 행 수를 돌려준다. 멱등.
pub async fn run_once(db: &MySqlPool) -> anyhow::Result<u64> {
    let res = sqlx::query(
        "UPDATE requests SET status = 'expired' \
         WHERE status = 'open' AND expires_at <= NOW()",
    )
    .execute(db)
    .await?;
    Ok(res.rows_affected())
}

pub fn spawn(db: MySqlPool) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(TICK);
        // 첫 tick은 즉시 발생 → 시작 직후 한 번 청소.
        loop {
            interval.tick().await;
            match run_once(&db).await {
                Ok(rows) if rows > 0 => {
                    tracing::info!(rows, "expired stale requests");
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::error!(error = %e, "expire task: query failed");
                }
            }
        }
    });
}
