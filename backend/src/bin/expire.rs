//! expire 태스크 1회 실행 바이너리 — k8s CronJob용.
//!
//! 사용법: `DATABASE_URL=… expire`
//! 만료된 open 요청을 expired로 바꾸고 바뀐 행 수를 출력한 뒤 종료한다.
//! 서버(`linenb-backend`)의 내장 루프와 같은 `run_once`를 호출한다.

use anyhow::Context;
use linenb_backend::{db, tasks::expire::run_once};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let url = std::env::var("DATABASE_URL").context("DATABASE_URL not set")?;
    let pool = db::connect(&url).await?;
    let rows = run_once(&pool).await?;
    println!("expire: {rows} request(s) marked expired");
    Ok(())
}
