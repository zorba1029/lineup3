//! Redis 세션 스토어 — PLAN2.md §2.2 키 4종의 유일한 접근 지점.
//! 키 스키마 정합성을 위해 Redis 명령은 이 모듈 밖으로 내보내지 않는다.

use std::sync::Arc;

use redis::aio::ConnectionManager;
use redis::AsyncCommands;

use crate::error::AppError;

#[derive(Debug, PartialEq, Eq)]
pub enum RotateOutcome { Ok, Reused, Gone }

#[derive(Debug, serde::Serialize)]
pub struct SessionInfo {
    pub sid: String,
    pub device: String,
    pub created_at: i64,
    pub last_used_at: i64,
}

#[derive(Debug)]
pub struct RevokedSession { pub cur_access_jti: String }

#[derive(Clone)]
pub struct SessionStore {
    conn: ConnectionManager,
    prefix: Arc<String>,
}

/// rotation을 원자화하는 compare-and-swap. PLAN2.md §3.2.
const ROTATE_LUA: &str = r#"
if redis.call('EXISTS', KEYS[1]) == 0 then return 'gone' end
local cur = redis.call('HGET', KEYS[1], 'cur_refresh_jti')
if cur ~= ARGV[1] then return 'reused' end
redis.call('HSET', KEYS[1], 'cur_refresh_jti', ARGV[2], 'cur_access_jti', ARGV[3], 'last_used_at', ARGV[5])
redis.call('HINCRBY', KEYS[1], 'rotations', 1)
redis.call('EXPIRE', KEYS[1], ARGV[4])
return 'ok'
"#;

impl SessionStore {
    pub fn new(conn: ConnectionManager, prefix: Arc<String>) -> Self {
        Self { conn, prefix }
    }

    fn k_sess(&self, sid: &str) -> String { format!("{}sess:{sid}", self.prefix) }
    fn k_user(&self, user_id: u64) -> String { format!("{}user_sess:{user_id}", self.prefix) }
    fn k_deny_jti(&self, jti: &str) -> String { format!("{}deny:jti:{jti}", self.prefix) }
    fn k_deny_user(&self, user_id: u64) -> String { format!("{}deny:user:{user_id}", self.prefix) }

    pub async fn create(
        &self, user_id: u64, sid: &str, refresh_jti: &str, access_jti: &str,
        device: &str, ttl_sec: i64,
    ) -> Result<(), AppError> {
        let now = chrono::Utc::now().timestamp();
        let mut conn = self.conn.clone();
        redis::pipe()
            .atomic()
            .hset_multiple(self.k_sess(sid), &[
                ("user_id", user_id.to_string()),
                ("cur_refresh_jti", refresh_jti.to_string()),
                ("cur_access_jti", access_jti.to_string()),
                ("device", device.to_string()),
                ("created_at", now.to_string()),
                ("last_used_at", now.to_string()),
                ("rotations", "0".to_string()),
            ])
            .expire(self.k_sess(sid), ttl_sec)
            .sadd(self.k_user(user_id), sid)
            .query_async::<()>(&mut conn)
            .await?;
        Ok(())
    }

    pub async fn rotate(
        &self, sid: &str, old_refresh_jti: &str, new_refresh_jti: &str,
        new_access_jti: &str, ttl_sec: i64,
    ) -> Result<RotateOutcome, AppError> {
        let now = chrono::Utc::now().timestamp();
        let mut conn = self.conn.clone();
        let out: String = redis::Script::new(ROTATE_LUA)
            .key(self.k_sess(sid))
            .arg(old_refresh_jti)
            .arg(new_refresh_jti)
            .arg(new_access_jti)
            .arg(ttl_sec)
            .arg(now)
            .invoke_async(&mut conn)
            .await?;
        Ok(match out.as_str() {
            "ok" => RotateOutcome::Ok,
            "reused" => RotateOutcome::Reused,
            _ => RotateOutcome::Gone,
        })
    }

    /// 세션 삭제. 삭제된 세션의 access jti를 돌려줘 호출자가 denylist에 넣게 한다.
    pub async fn revoke(&self, sid: &str) -> Result<Option<RevokedSession>, AppError> {
        let mut conn = self.conn.clone();
        let (user_id, access_jti): (Option<String>, Option<String>) = redis::pipe()
            .hget(self.k_sess(sid), "user_id")
            .hget(self.k_sess(sid), "cur_access_jti")
            .query_async(&mut conn)
            .await?;
        let (Some(user_id), Some(access_jti)) = (user_id, access_jti) else {
            return Ok(None);
        };
        let Ok(uid) = user_id.parse::<u64>() else {
            // 손상된 세션 해시 — user_sess:0 오염 대신 해시만 제거하고 없는 세션으로 취급
            tracing::error!(sid, user_id, "corrupt session hash: unparseable user_id");
            let _: () = conn.del(self.k_sess(sid)).await?;
            return Ok(None);
        };
        redis::pipe()
            .del(self.k_sess(sid))
            .srem(self.k_user(uid), sid)
            .query_async::<()>(&mut conn)
            .await?;
        Ok(Some(RevokedSession { cur_access_jti: access_jti }))
    }

    /// 전 세션 삭제 + watermark(현재 시각) 설정 — 이전 발급 access 전부 거부.
    pub async fn revoke_all(&self, user_id: u64, access_ttl_sec: i64) -> Result<(), AppError> {
        let mut conn = self.conn.clone();
        let sids: Vec<String> = conn.smembers(self.k_user(user_id)).await?;
        let mut pipe = redis::pipe();
        for sid in &sids {
            pipe.del(self.k_sess(sid));
        }
        pipe.del(self.k_user(user_id));
        // watermark = now + 1: 같은 초에 발급된 access token도 확실히 거부.
        // logout-all 직후 1초 안의 신규 로그인도 거부되는 부작용은 수용. (PLAN2.md §7)
        let now = chrono::Utc::now().timestamp();
        pipe.set_ex(self.k_deny_user(user_id), now + 1, access_ttl_sec as u64);
        pipe.query_async::<()>(&mut conn).await?;
        Ok(())
    }

    /// 살아있는 세션 목록. 죽은 sid는 SET에서 lazy 정리.
    pub async fn list(&self, user_id: u64) -> Result<Vec<SessionInfo>, AppError> {
        let mut conn = self.conn.clone();
        let sids: Vec<String> = conn.smembers(self.k_user(user_id)).await?;
        let mut alive = Vec::new();
        let mut dead = Vec::new();
        for sid in sids {
            let f: Vec<Option<String>> = redis::cmd("HMGET")
                .arg(self.k_sess(&sid))
                .arg("device").arg("created_at").arg("last_used_at")
                .query_async(&mut conn)
                .await?;
            match (&f[0], &f[1], &f[2]) {
                (Some(device), Some(c), Some(l)) => alive.push(SessionInfo {
                    sid,
                    device: device.clone(),
                    created_at: c.parse().unwrap_or(0),
                    last_used_at: l.parse().unwrap_or(0),
                }),
                _ => dead.push(sid),
            }
        }
        if !dead.is_empty() {
            let mut pipe = redis::pipe();
            for sid in &dead {
                pipe.srem(self.k_user(user_id), sid);
            }
            pipe.query_async::<()>(&mut conn).await?;
        }
        alive.sort_by_key(|b| std::cmp::Reverse(b.last_used_at));
        Ok(alive)
    }

    pub async fn owner_of(&self, sid: &str) -> Result<Option<u64>, AppError> {
        let mut conn = self.conn.clone();
        let user_id: Option<String> = conn.hget(self.k_sess(sid), "user_id").await?;
        Ok(user_id.and_then(|s| s.parse().ok()))
    }

    pub async fn deny_access(&self, jti: &str, remaining_sec: i64) -> Result<(), AppError> {
        let mut conn = self.conn.clone();
        conn.set_ex::<_, _, ()>(self.k_deny_jti(jti), 1, remaining_sec.max(1) as u64).await?;
        Ok(())
    }

    /// denylist + user watermark 검사. 파이프라인 1 round-trip.
    pub async fn is_access_denied(&self, jti: &str, user_id: u64, iat: i64) -> Result<bool, AppError> {
        let mut conn = self.conn.clone();
        let (denied, watermark): (bool, Option<i64>) = redis::pipe()
            .exists(self.k_deny_jti(jti))
            .get(self.k_deny_user(user_id))
            .query_async(&mut conn)
            .await?;
        Ok(denied || watermark.is_some_and(|w| iat < w))
    }
}
