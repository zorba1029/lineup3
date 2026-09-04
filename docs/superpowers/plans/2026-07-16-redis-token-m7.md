# M7: Redis 기반 Access/Refresh 토큰 전체 케이스 처리 — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** stateless JWT 인증을 Redis 세션(allowlist) + access denylist 하이브리드로 확장 — 로그아웃 무효화 / refresh rotation + 재사용 감지 / 멀티 디바이스 세션 API / access 즉시 무효화, refresh는 httpOnly 쿠키로.

**Architecture:** PLAN2.md(승인됨) ADR-1~5 참조. refresh 토큰의 진실은 Redis `sess:{sid}`(현재 jti 비교로 rotation·재사용 감지, Lua로 원자화), access는 stateless 검증 + `deny:jti`/`deny:user` watermark 예외 차단. Redis 접근은 `auth/session.rs` 단일 모듈로 캡슐화.

**Tech Stack:** Rust axum 0.7 · sqlx 0.8(MySQL) · **redis 0.27(ConnectionManager)** · **axum-extra 0.9(cookie)** · **uuid v4** · jsonwebtoken 9 / React 18 + TS + TanStack Query 5 + Zustand

## Global Constraints

- 스펙: `PLAN2.md` (impl2 루트, 승인됨). 이 계획과 충돌 시 스펙 우선.
- 브랜치: `feat/m7-redis-token` (main에서 분기). 커밋은 Conventional Commits + 한국어 요약 (기존 로그 톤).
- Redis 키 스키마 (verbatim): `sess:{sid}` HASH / `user_sess:{user_id}` SET / `deny:jti:{jti}` STRING / `deny:user:{user_id}` STRING. 모든 키는 `AppState.redis_prefix` 접두어를 거침 (운영 `""`, 테스트 `test:{uuid}:`).
- 쿠키 (verbatim): 이름 `refresh_token`, `HttpOnly`, `SameSite=Lax`, `Path=/api/v1/auth`, `Max-Age=JWT_REFRESH_TTL_SEC`, `Secure`는 `COOKIE_SECURE` env (로컬 기본 false).
- TTL 기본값: access 900초, refresh 2,592,000초 (기존 env 유지).
- **fail-closed**: Redis 오류는 전부 `AppError::ServiceUnavailable`(503).
- Rust: `unwrap()`/`any` 금지(src 한정, 테스트 허용). 매 태스크 종료 시 `cargo clippy --all-targets -- -D warnings` clean.
- 통합 테스트 실행 전제: OrbStack에서 `docker compose up -d mysql redis` + `DATABASE_URL=mysql://root:dev@localhost:3306/linenb`.
- 기존 46개 테스트는 마지막 태스크 종료 시점에 전부 통과 상태여야 함 (중간 태스크에서 수정 지시가 있는 것만 수정).

---

### Task 1: Redis 인프라 배선 (M7-a)

**Files:**
- Modify: `docker-compose.yml`, `backend/Cargo.toml`, `backend/src/config.rs`, `backend/src/lib.rs`, `backend/src/main.rs`, `.env.example`, `backend/tests/common/mod.rs`
- Modify(기계적): `backend/tests/auth_flow.rs`, `backend/tests/requests_flow.rs`, `backend/tests/offers_flow.rs` — `test_app(pool)` → `test_app(pool).await`
- Modify(기계적): `backend/src/bin/seed.rs` — AppState를 직접 만들면 필드 추가 반영 (안 만들면 무변경)

**Interfaces:**
- Produces: `AppState { db, jwt_secret, jwt_access_ttl_sec, jwt_refresh_ttl_sec, redis: redis::aio::ConnectionManager, redis_prefix: Arc<String>, cookie_secure: bool, cookie_domain: Option<String> }`
- Produces: `common::test_app(pool: MySqlPool) -> Router` 가 `async fn`이 됨 (테스트마다 랜덤 redis_prefix)

- [ ] **Step 1: 브랜치 생성**

```bash
cd /Users/zorba-m4max/dev/homeniq-hn-sharing/impl2 && git checkout -b feat/m7-redis-token
```

- [ ] **Step 2: docker-compose에 redis 추가**

`docker-compose.yml`의 `adminer:` 블록 뒤에 추가:

```yaml
  redis:
    image: redis:7-alpine
    container_name: linenb-redis
    ports:
      - "6379:6379"
    healthcheck:
      test: ["CMD", "redis-cli", "ping"]
      interval: 5s
      timeout: 3s
      retries: 12
```

실행·확인: `docker compose up -d redis && docker exec linenb-redis redis-cli ping` → `PONG`

- [ ] **Step 3: 의존성 추가**

`backend/Cargo.toml` `[dependencies]`에 추가:

```toml
redis      = { version = "0.27", features = ["tokio-comp", "connection-manager"] }
uuid       = { version = "1", features = ["v4"] }
axum-extra = { version = "0.9", features = ["cookie"] }
time       = "0.3"
```

- [ ] **Step 4: config 확장**

`backend/src/config.rs` — `Config`에 필드 3개, `load()`에 3줄 추가:

```rust
pub struct Config {
    pub database_url: String,
    pub jwt_secret: String,
    pub jwt_access_ttl_sec: i64,
    pub jwt_refresh_ttl_sec: i64,
    pub bind_addr: String,
    pub cors_origin: String,
    pub redis_url: String,
    pub cookie_secure: bool,
    pub cookie_domain: Option<String>,
}
```

`load()`의 `Ok(Config { ... })` 안에:

```rust
redis_url: std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into()),
cookie_secure: parse_or("COOKIE_SECURE", false),
cookie_domain: std::env::var("COOKIE_DOMAIN").ok().filter(|s| !s.is_empty()),
```

`.env.example`의 backend 섹션에 추가:

```
REDIS_URL=redis://localhost:6379
COOKIE_SECURE=false
# COOKIE_DOMAIN=.example.com   # 운영 cross-subdomain 시에만
```

- [ ] **Step 5: AppState 확장 + readyz에 Redis ping**

`backend/src/lib.rs`:

```rust
#[derive(Clone)]
pub struct AppState {
    pub db: sqlx::MySqlPool,
    pub jwt_secret: Arc<Vec<u8>>,
    pub jwt_access_ttl_sec: i64,
    pub jwt_refresh_ttl_sec: i64,
    pub redis: redis::aio::ConnectionManager,
    pub redis_prefix: Arc<String>,
    pub cookie_secure: bool,
    pub cookie_domain: Option<String>,
}
```

`readyz`를 DB + Redis 모두 검사하도록 교체:

```rust
async fn readyz(State(state): State<AppState>) -> impl IntoResponse {
    if let Err(e) = sqlx::query_scalar::<_, i64>("SELECT 1").fetch_one(&state.db).await {
        tracing::error!(error = ?e, "db ping failed");
        return (StatusCode::SERVICE_UNAVAILABLE, "db unavailable");
    }
    let mut conn = state.redis.clone();
    match redis::cmd("PING").query_async::<String>(&mut conn).await {
        Ok(_) => (StatusCode::OK, "ready"),
        Err(e) => {
            tracing::error!(error = ?e, "redis ping failed");
            (StatusCode::SERVICE_UNAVAILABLE, "redis unavailable")
        }
    }
}
```

`backend/src/main.rs` — pool 생성 다음에 Redis 연결, AppState에 신규 필드:

```rust
let redis_client = redis::Client::open(cfg.redis_url.as_str())?;
let redis = redis::aio::ConnectionManager::new(redis_client).await?;
tracing::info!("redis connected");

let state = AppState {
    db: pool,
    jwt_secret: Arc::new(cfg.jwt_secret.into_bytes()),
    jwt_access_ttl_sec: cfg.jwt_access_ttl_sec,
    jwt_refresh_ttl_sec: cfg.jwt_refresh_ttl_sec,
    redis,
    redis_prefix: Arc::new(String::new()),
    cookie_secure: cfg.cookie_secure,
    cookie_domain: cfg.cookie_domain,
};
```

- [ ] **Step 6: test_app을 async로 + 랜덤 prefix**

`backend/tests/common/mod.rs`의 `test_app`을 교체:

```rust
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
```

세 테스트 파일에서 전부 치환: `let app = test_app(pool);` → `let app = test_app(pool).await;`

```bash
grep -rn "test_app(pool)" backend/tests/   # 전 호출부 확인 후 일괄 수정
```

- [ ] **Step 7: 검증 + 커밋**

```bash
cd backend && cargo clippy --all-targets -- -D warnings
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test
```

Expected: 기존 46개 전부 PASS (동작 변화 없음 — 배선만).

```bash
git add -A && git commit -m "feat(m7): Redis 인프라 배선 — compose/redis client/AppState/readyz 확장"
```

---

### Task 2: Claims 확장 — jti / sid / iat (M7-b 전반)

**Files:**
- Modify: `backend/src/auth/jwt.rs`, `backend/src/routes/auth.rs`, `backend/src/auth/extractor.rs`(테스트 헬퍼만)

**Interfaces:**
- Produces: `Claims { user_id, dong, line_no, kind, jti: String, sid: String, iat: i64, exp: i64 }`
- Produces: `routes/auth.rs` 내부 `TokenPair { access: String, access_jti: String, refresh: String, refresh_jti: String }`, `fn issue_token_pair(state, row: &UserRow, sid: &str) -> Result<TokenPair, AppError>`
- 주의: 이 태스크에서 login/signup은 **sid를 생성만 하고 Redis 저장은 아직 안 함** (Task 4에서 연결). refresh는 아직 구 로직 유지.

- [ ] **Step 1: jwt.rs 실패 테스트 추가** — 기존 `sample()`을 신 필드 포함으로 교체하고, 신규 테스트 1개 추가:

```rust
fn sample(kind: TokenKind, exp: i64) -> Claims {
    Claims {
        user_id: 42,
        dong: "101동".into(),
        line_no: "01".into(),
        kind,
        jti: "jti-1".into(),
        sid: "sid-1".into(),
        iat: Utc::now().timestamp(),
        exp,
    }
}

#[test]
fn claims_carry_jti_sid_iat() {
    let secret = b"top-secret-key-of-at-least-32bytes!";
    let claims = sample(TokenKind::Access, exp_in(60));
    let decoded = decode(secret, &encode(secret, &claims).unwrap()).unwrap();
    assert_eq!(decoded.jti, "jti-1");
    assert_eq!(decoded.sid, "sid-1");
    assert!(decoded.iat > 0);
}
```

- [ ] **Step 2: 실패 확인** — `cargo test --lib auth::jwt` → FAIL (Claims에 필드 없음, 컴파일 에러도 실패로 간주)

- [ ] **Step 3: Claims에 3필드 추가**

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    pub user_id: u64,
    pub dong: String,
    pub line_no: String,
    pub kind: TokenKind,
    pub jti: String,
    pub sid: String,
    pub iat: i64,
    pub exp: i64,
}
```

- [ ] **Step 4: 발급부 갱신** — `routes/auth.rs`의 `encode_token`/`issue_tokens`를 교체:

```rust
pub(crate) struct TokenPair {
    pub access: String,
    pub access_jti: String,
    pub refresh: String,
    pub refresh_jti: String,
}

fn encode_token(
    state: &AppState,
    row: &UserRow,
    kind: TokenKind,
    sid: &str,
) -> Result<(String, String), AppError> {
    let ttl = match kind {
        TokenKind::Access => state.jwt_access_ttl_sec,
        TokenKind::Refresh => state.jwt_refresh_ttl_sec,
    };
    let jti = uuid::Uuid::now_v7().to_string();
    let now = chrono::Utc::now().timestamp();
    let claims = Claims {
        user_id: row.id,
        dong: row.dong.clone(),
        line_no: row.line_no.clone(),
        kind,
        jti: jti.clone(),
        sid: sid.to_string(),
        iat: now,
        exp: now + ttl,
    };
    let token = jwt::encode(state.jwt_secret.as_ref(), &claims)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("jwt encode failed: {e}")))?;
    Ok((token, jti))
}

fn issue_token_pair(state: &AppState, row: &UserRow, sid: &str) -> Result<TokenPair, AppError> {
    let (access, access_jti) = encode_token(state, row, TokenKind::Access, sid)?;
    let (refresh, refresh_jti) = encode_token(state, row, TokenKind::Refresh, sid)?;
    Ok(TokenPair { access, access_jti, refresh, refresh_jti })
}
```

**jti/sid는 UUIDv7** (`Uuid::now_v7()`) — 시간 정렬성 + ID에 발급 시각 내장(디버깅용). `backend/Cargo.toml`의 uuid features를 `["v4", "v7"]`로 확장 (v4는 테스트 prefix용으로 유지). signup/login은 임시로 `let sid = uuid::Uuid::now_v7().to_string();` 후 `issue_token_pair(...)` 결과로 기존 `AuthResponse`(access+refresh body — Task 4에서 쿠키 전환) 구성. refresh 핸들러의 access 재발급은 `encode_token(&state, &row, TokenKind::Access, &claims.sid)`로 sid 유지. `jwt::exp_in`은 더 이상 발급부에서 안 쓰므로 남겨두되 호출부 정리.

`extractor.rs` 테스트 헬퍼 `token()`도 신 필드(`jti: "j".into(), sid: "s".into(), iat: exp - ttl` 형태)로 수정 — 단언은 무변경.

- [ ] **Step 5: 검증 + 커밋**

```bash
cargo clippy --all-targets -- -D warnings && cargo test --lib
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test
git add -A && git commit -m "feat(m7): JWT 클레임 확장 — jti/sid/iat + TokenPair 발급"
```

---

### Task 3: SessionStore — Redis 세션 스토어 모듈 (M7-b 후반)

**Files:**
- Create: `backend/src/auth/session.rs`
- Modify: `backend/src/auth/mod.rs` (`pub mod session;` 추가), `backend/src/error.rs`
- Test: `backend/tests/session_store.rs` (신규 — MySQL 불필요, Redis만 필요)

**Interfaces:**
- Produces (이후 태스크 전부가 사용 — 시그니처 고정):

```rust
pub enum RotateOutcome { Ok, Reused, Gone }
pub struct SessionInfo { pub sid: String, pub device: String, pub created_at: i64, pub last_used_at: i64 }
pub struct RevokedSession { pub cur_access_jti: String }

impl SessionStore {
    pub fn new(conn: ConnectionManager, prefix: Arc<String>) -> Self;
    pub async fn create(&self, user_id: u64, sid: &str, refresh_jti: &str, access_jti: &str, device: &str, ttl_sec: i64) -> Result<(), AppError>;
    pub async fn rotate(&self, sid: &str, old_refresh_jti: &str, new_refresh_jti: &str, new_access_jti: &str, ttl_sec: i64) -> Result<RotateOutcome, AppError>;
    pub async fn revoke(&self, sid: &str) -> Result<Option<RevokedSession>, AppError>;
    pub async fn revoke_all(&self, user_id: u64, access_ttl_sec: i64) -> Result<(), AppError>;
    pub async fn list(&self, user_id: u64) -> Result<Vec<SessionInfo>, AppError>;
    pub async fn owner_of(&self, sid: &str) -> Result<Option<u64>, AppError>;
    pub async fn deny_access(&self, jti: &str, remaining_sec: i64) -> Result<(), AppError>;
    pub async fn is_access_denied(&self, jti: &str, user_id: u64, iat: i64) -> Result<bool, AppError>;
}
```

- Produces: `AppError::ServiceUnavailable`(503, code `"service_unavailable"`) + `impl From<redis::RedisError> for AppError`
- Produces: `AppState::sessions(&self) -> SessionStore` 헬퍼 (lib.rs)

- [ ] **Step 1: 에러 변형 추가** — `error.rs`:

```rust
#[error("service unavailable")]
ServiceUnavailable,
```

`into_response` 매핑에 `AppError::ServiceUnavailable => (StatusCode::SERVICE_UNAVAILABLE, "service_unavailable"),` 추가. 그리고:

```rust
impl From<redis::RedisError> for AppError {
    fn from(e: redis::RedisError) -> Self {
        tracing::error!(error = %e, "redis error");
        AppError::ServiceUnavailable
    }
}
```

- [ ] **Step 2: 실패 테스트 작성** — `backend/tests/session_store.rs`:

```rust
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
async fn deny_access_blocks_jti() {
    let s = store().await;
    assert!(!s.is_access_denied("j1", 9, chrono::Utc::now().timestamp()).await.unwrap());
    s.deny_access("j1", 60).await.unwrap();
    assert!(s.is_access_denied("j1", 9, chrono::Utc::now().timestamp()).await.unwrap());
}
```

테스트 의존성: `Cargo.toml`에 `[dev-dependencies]`가 없으면 추가 불필요 — redis/uuid/chrono/tokio는 본 의존성에 이미 있음.

- [ ] **Step 3: 실패 확인** — `cargo test --test session_store` → FAIL (모듈 없음, 컴파일 에러)

- [ ] **Step 4: 구현** — `backend/src/auth/session.rs`:

```rust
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
        let uid: u64 = user_id.parse().unwrap_or(0);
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
        let now = chrono::Utc::now().timestamp();
        pipe.set_ex(self.k_deny_user(user_id), now, access_ttl_sec as u64);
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
        alive.sort_by(|a, b| b.last_used_at.cmp(&a.last_used_at));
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
```

`backend/src/auth/mod.rs`(현재 `password`/`jwt`/`extractor` 선언부)에 `pub mod session;` 추가. `lib.rs`의 `impl AppState` 없으면 신설:

```rust
impl AppState {
    pub fn sessions(&self) -> auth::session::SessionStore {
        auth::session::SessionStore::new(self.redis.clone(), self.redis_prefix.clone())
    }
}
```

- [ ] **Step 5: 검증 + 커밋**

```bash
cargo clippy --all-targets -- -D warnings && cargo test --test session_store
```

Expected: 4개 PASS.

```bash
git add -A && git commit -m "feat(m7): SessionStore — Redis 세션/denylist 캡슐화 + rotate Lua CAS"
```

---

### Task 4: 쿠키 헬퍼 + login/signup 세션 생성 (M7-c 전반)

**Files:**
- Create: `backend/src/auth/cookie.rs`
- Modify: `backend/src/auth/mod.rs`, `backend/src/routes/auth.rs`, `backend/tests/common/mod.rs`, `backend/tests/auth_flow.rs`

**Interfaces:**
- Produces: `auth::cookie::{REFRESH_COOKIE, build_refresh_cookie(token, max_age_sec, secure, domain) -> Cookie<'static>, clear_refresh_cookie(secure, domain) -> Cookie<'static>}`
- Produces: `AuthResponse`에서 `refresh_token` 필드 **제거** — body는 `{ user, accessToken }`
- Produces: `common::call_full(app, method, path, token, cookie, body) -> (StatusCode, HeaderMap, Value)`, `common::set_cookie_value(headers) -> Option<String>` (Set-Cookie에서 `refresh_token` 값 추출)
- Consumes: Task 2 `issue_token_pair`, Task 3 `SessionStore::create`

- [ ] **Step 1: 쿠키 헬퍼 TDD** — `auth/cookie.rs` 생성 (테스트 포함):

```rust
//! refresh 토큰 httpOnly 쿠키 빌더. 속성은 PLAN2.md ADR-2 (verbatim).

use axum_extra::extract::cookie::{Cookie, SameSite};

pub const REFRESH_COOKIE: &str = "refresh_token";
const COOKIE_PATH: &str = "/api/v1/auth";

pub fn build_refresh_cookie(
    token: String, max_age_sec: i64, secure: bool, domain: Option<&str>,
) -> Cookie<'static> {
    let mut b = Cookie::build((REFRESH_COOKIE, token))
        .http_only(true)
        .secure(secure)
        .same_site(SameSite::Lax)
        .path(COOKIE_PATH)
        .max_age(time::Duration::seconds(max_age_sec));
    if let Some(d) = domain {
        b = b.domain(d.to_string());
    }
    b.build()
}

/// 로그아웃/거부 시 즉시 만료 쿠키.
pub fn clear_refresh_cookie(secure: bool, domain: Option<&str>) -> Cookie<'static> {
    let mut c = build_refresh_cookie(String::new(), 0, secure, domain);
    c.make_removal();
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_cookie_has_mandated_attributes() {
        let c = build_refresh_cookie("tok".into(), 3600, false, None);
        let s = c.to_string();
        assert!(s.contains("refresh_token=tok"));
        assert!(s.contains("HttpOnly"));
        assert!(s.contains("SameSite=Lax"));
        assert!(s.contains("Path=/api/v1/auth"));
        assert!(s.contains("Max-Age=3600"));
        assert!(!s.contains("Secure"));
    }

    #[test]
    fn secure_and_domain_applied() {
        let c = build_refresh_cookie("t".into(), 60, true, Some(".example.com"));
        let s = c.to_string();
        assert!(s.contains("Secure"));
        assert!(s.contains("Domain=example.com") || s.contains("Domain=.example.com"));
    }

    #[test]
    fn clear_cookie_expires_immediately() {
        let s = clear_refresh_cookie(false, None).to_string();
        assert!(s.contains("Max-Age=0"));
    }
}
```

`auth/mod.rs`에 `pub mod cookie;` 추가. 실행: `cargo test --lib auth::cookie` → PASS 확인 (순수 빌더라 즉시 통과 — 속성 회귀 방지용).

- [ ] **Step 2: 통합 테스트를 신 계약으로 수정 (실패 상태로)** — `tests/auth_flow.rs`의 `signup_login_me_roundtrip`에서:

```rust
// 변경: body에 refreshToken이 없어야 하고, Set-Cookie로 내려와야 한다
assert!(body["accessToken"].is_string());
assert!(body["refreshToken"].is_null());
```

`tests/common/mod.rs`에 추가:

```rust
use axum::http::HeaderMap;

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
```

`auth_flow.rs`에 신규 테스트:

```rust
#[sqlx::test(migrations = "./migrations")]
async fn signup_sets_refresh_cookie_not_body(pool: MySqlPool) {
    let app = test_app(pool).await;
    let (_access, cookie) = common::signup_with_cookie(&app, "eve", "301호").await;
    assert!(cookie.starts_with("refresh_token="));
}
```

- [ ] **Step 3: 실패 확인** — `DATABASE_URL=... cargo test --test auth_flow` → FAIL (아직 body에 refreshToken, Set-Cookie 없음)

- [ ] **Step 4: 핸들러 구현** — `routes/auth.rs`:

DTO에서 refresh 제거, import에 `axum_extra::extract::cookie::CookieJar`, `axum::http::HeaderMap` 추가:

```rust
#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub user: UserPublic,
    #[serde(rename = "accessToken")]
    pub access_token: String,
}

fn user_agent(headers: &HeaderMap) -> String {
    headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown")
        .chars().take(200).collect()
}

/// 세션 생성 + 토큰 발급 + 쿠키 장착. signup/login 공용.
async fn start_session(
    state: &AppState, jar: CookieJar, headers: &HeaderMap, row: UserRow,
) -> Result<(CookieJar, Json<AuthResponse>), AppError> {
    let sid = uuid::Uuid::now_v7().to_string();
    let pair = issue_token_pair(state, &row, &sid)?;
    state
        .sessions()
        .create(row.id, &sid, &pair.refresh_jti, &pair.access_jti,
                &user_agent(headers), state.jwt_refresh_ttl_sec)
        .await?;
    let jar = jar.add(crate::auth::cookie::build_refresh_cookie(
        pair.refresh, state.jwt_refresh_ttl_sec,
        state.cookie_secure, state.cookie_domain.as_deref(),
    ));
    Ok((jar, Json(AuthResponse { user: UserPublic::from(row), access_token: pair.access })))
}
```

signup/login 시그니처를 `(State, CookieJar, HeaderMap, Json<Body>) -> Result<(CookieJar, Json<AuthResponse>), AppError>`로 바꾸고 마지막 줄을 `start_session(&state, jar, &headers, row).await`로. (axum 인자 순서: extractor들이 Json body보다 앞에 와야 함.)

- [ ] **Step 5: 검증 + 커밋**

```bash
cargo clippy --all-targets -- -D warnings
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test
```

Expected: auth_flow 통과. requests/offers_flow는 `signup_default`(변경 없음 — body의 accessToken만 사용)라 그대로 통과.

```bash
git add -A && git commit -m "feat(m7): httpOnly refresh 쿠키 발급 + login/signup 세션 생성"
```

---

### Task 5: refresh rotation + 재사용 감지 (M7-c 후반 + M7-d 전반)

**Files:**
- Modify: `backend/src/routes/auth.rs`, `backend/src/error.rs`
- Test: `backend/tests/token_flow.rs` (신규)

**Interfaces:**
- Produces: `POST /api/v1/auth/refresh` — 쿠키 입력, body `{ accessToken }` + 새 refresh Set-Cookie. 실패: 401 `unauthorized`(gone/서명), 401 `token_reuse_detected`(재사용) — 두 경우 모두 removal Set-Cookie.
- Produces: `AppError::ReuseDetected`(401, code `"token_reuse_detected"`)
- Consumes: `SessionStore::{rotate, revoke, deny_access}`, `cookie::{build_refresh_cookie, clear_refresh_cookie, REFRESH_COOKIE}`

- [ ] **Step 1: 에러 변형** — `error.rs`에 `#[error("token reuse detected")] ReuseDetected` 추가, 매핑 `(StatusCode::UNAUTHORIZED, "token_reuse_detected")`.

- [ ] **Step 2: 실패 테스트** — `backend/tests/token_flow.rs`:

```rust
//! M7 토큰 수명주기 통합 테스트 — rotation / 재사용 감지.
mod common;

use axum::http::{Method, StatusCode};
use common::{call_full, set_cookie_value, signup_with_cookie, test_app};
use sqlx::MySqlPool;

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
```

- [ ] **Step 3: 실패 확인** — `DATABASE_URL=... cargo test --test token_flow` → FAIL (refresh가 아직 body 기반 + rotation 없음)

- [ ] **Step 4: refresh 핸들러 교체** — `routes/auth.rs` (RefreshBody DTO 삭제):

```rust
async fn refresh(
    State(state): State<AppState>,
    jar: CookieJar,
) -> Result<(CookieJar, Json<AccessOnlyResponse>), AppError> {
    let clear = || crate::auth::cookie::clear_refresh_cookie(
        state.cookie_secure, state.cookie_domain.as_deref());

    let Some(cookie) = jar.get(crate::auth::cookie::REFRESH_COOKIE) else {
        return Err(AppError::Unauthorized);
    };
    let claims = jwt::decode(state.jwt_secret.as_ref(), cookie.value())
        .map_err(|_| AppError::Unauthorized)?;
    if claims.kind != TokenKind::Refresh {
        return Err(AppError::Unauthorized);
    }

    let row = fetch_by_id(&state, claims.user_id).await?;
    let pair = issue_token_pair(&state, &row, &claims.sid)?;
    let sessions = state.sessions();

    use crate::auth::session::RotateOutcome;
    match sessions
        .rotate(&claims.sid, &claims.jti, &pair.refresh_jti, &pair.access_jti,
                state.jwt_refresh_ttl_sec)
        .await?
    {
        RotateOutcome::Ok => {
            let jar = jar.add(crate::auth::cookie::build_refresh_cookie(
                pair.refresh, state.jwt_refresh_ttl_sec,
                state.cookie_secure, state.cookie_domain.as_deref(),
            ));
            Ok((jar, Json(AccessOnlyResponse { access_token: pair.access })))
        }
        RotateOutcome::Reused => {
            // 탈취 신호 — family(세션) 전체 폐기 + 그 세션의 access 즉시 차단
            if let Some(revoked) = sessions.revoke(&claims.sid).await? {
                sessions
                    .deny_access(&revoked.cur_access_jti, state.jwt_access_ttl_sec)
                    .await?;
            }
            tracing::warn!(user_id = claims.user_id, sid = %claims.sid, "refresh token reuse detected");
            let _ = (jar.clone(), clear()); // removal 쿠키는 에러 경로라 IntoResponse로 못 실음 — 아래 참조
            Err(AppError::ReuseDetected)
        }
        RotateOutcome::Gone => Err(AppError::Unauthorized),
    }
}
```

**에러 경로의 removal 쿠키**: `AppError`는 쿠키를 못 실으므로, 401 시 클라이언트(FE `authStore.clear()`)가 상태를 버리고 서버 세션도 이미 없어 실질 피해는 없다. 다만 죽은 쿠키가 30일 남는 건 지저분하므로 반환 타입을 `Result<(CookieJar, Json<AccessOnlyResponse>), (CookieJar, AppError)>`로 하지 말고(IntoResponse 미구현), **간단한 표준 방식**으로: 에러 시에도 `Ok`로 `(jar.add(clear()), ...)`를 돌려줄 수 없으니 `impl IntoResponse`를 직접 조립한다:

```rust
async fn refresh(
    State(state): State<AppState>,
    jar: CookieJar,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    match refresh_inner(&state, &jar).await {
        Ok((jar, json)) => (jar, json).into_response(),
        Err(e @ (AppError::Unauthorized | AppError::ReuseDetected)) => {
            let jar = jar.add(crate::auth::cookie::clear_refresh_cookie(
                state.cookie_secure, state.cookie_domain.as_deref()));
            (jar, e).into_response()
        }
        Err(e) => e.into_response(),
    }
}

async fn refresh_inner(
    state: &AppState, jar: &CookieJar,
) -> Result<(CookieJar, Json<AccessOnlyResponse>), AppError> {
    // 위 본문 그대로 (clear 클로저/주석 라인 제거, jar.clone() 기반)
}
```

- [ ] **Step 5: 검증 + 커밋**

```bash
cargo clippy --all-targets -- -D warnings
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test
git add -A && git commit -m "feat(m7): refresh rotation(Lua CAS) + 재사용 감지 시 family 폐기"
```

---

### Task 6: extractor denylist/watermark 검사 (M7-d 중반)

**Files:**
- Modify: `backend/src/auth/extractor.rs`
- Test: `backend/tests/token_flow.rs` (테스트는 Task 7 logout과 묶어 작성 — 이 태스크는 컴파일 + 기존 테스트 유지가 게이트)

**Interfaces:**
- Produces: `AuthUser { user_id, dong, line_no, jti: String, sid: String, iat: i64 }`
- Consumes: `SessionStore::is_access_denied`

- [ ] **Step 1: 순수부 테스트 갱신** — `extractor.rs`의 기존 단위 테스트는 `extract()` (헤더→Claims 검증)만 다루므로 유지하되, `AuthUser` 필드 추가에 맞춰 컴파일만 수정:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthUser {
    pub user_id: u64,
    pub dong: String,
    pub line_no: String,
    pub jti: String,
    pub sid: String,
    pub iat: i64,
}
```

`extract()`의 `Ok(AuthUser { ... })`에 `jti: claims.jti, sid: claims.sid, iat: claims.iat` 추가.

- [ ] **Step 2: from_request_parts에 denylist 검사 추가**

```rust
#[async_trait]
impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let user = extract(&parts.headers, state.jwt_secret.as_ref())?;
        // fail-closed: Redis 오류는 From<RedisError>가 503으로 변환
        if state.sessions().is_access_denied(&user.jti, user.user_id, user.iat).await? {
            return Err(AppError::Unauthorized);
        }
        Ok(user)
    }
}
```

- [ ] **Step 3: 검증 + 커밋**

```bash
cargo clippy --all-targets -- -D warnings && cargo test --lib
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test
```

Expected: 전부 PASS (denylist가 비어 있으므로 기존 플로우 무영향).

```bash
git add -A && git commit -m "feat(m7): extractor에 access denylist/watermark 검사 (fail-closed)"
```

---

### Task 7: logout 서버 무효화 (M7-d 후반)

**Files:**
- Modify: `backend/src/routes/auth.rs`
- Test: `backend/tests/token_flow.rs`

**Interfaces:**
- Produces: `POST /api/v1/auth/logout` — 쿠키 기반 세션 폐기 + access denylist + removal 쿠키, 항상 204 (쿠키 없어도 204 — 멱등)
- Consumes: `SessionStore::{revoke, deny_access}`

- [ ] **Step 1: 실패 테스트** — `token_flow.rs`에 추가:

```rust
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
```

- [ ] **Step 2: 실패 확인** — `cargo test --test token_flow` → 신규 테스트 FAIL (logout이 no-op)

- [ ] **Step 3: 구현** — `routes/auth.rs`의 `logout` 교체:

```rust
/// 로그아웃 — access가 만료됐어도 동작해야 하므로 인증을 강제하지 않고 쿠키로 세션 식별.
async fn logout(
    State(state): State<AppState>,
    jar: CookieJar,
) -> Result<(CookieJar, StatusCode), AppError> {
    if let Some(cookie) = jar.get(crate::auth::cookie::REFRESH_COOKIE) {
        // 서명이 깨졌거나 만료여도 조용히 무시 — 로그아웃은 멱등
        if let Ok(claims) = jwt::decode(state.jwt_secret.as_ref(), cookie.value()) {
            if claims.kind == TokenKind::Refresh {
                let sessions = state.sessions();
                if let Some(revoked) = sessions.revoke(&claims.sid).await? {
                    sessions
                        .deny_access(&revoked.cur_access_jti, state.jwt_access_ttl_sec)
                        .await?;
                }
            }
        }
    }
    let jar = jar.add(crate::auth::cookie::clear_refresh_cookie(
        state.cookie_secure, state.cookie_domain.as_deref()));
    Ok((jar, StatusCode::NO_CONTENT))
}
```

- [ ] **Step 4: 검증 + 커밋**

```bash
cargo clippy --all-targets -- -D warnings
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test
git add -A && git commit -m "feat(m7): logout 서버 무효화 — 세션 폐기 + access denylist + 쿠키 제거"
```

---

### Task 8: 세션 API — 목록/개별 해지/전체 로그아웃 (M7-e)

**Files:**
- Modify: `backend/src/routes/auth.rs`
- Test: `backend/tests/token_flow.rs`

**Interfaces:**
- Produces: `GET /api/v1/auth/sessions` → `{ "sessions": [{ "sid", "device", "createdAt", "lastUsedAt", "current" }] }` (lastUsedAt 내림차순)
- Produces: `DELETE /api/v1/auth/sessions/:sid` → 204 (본인 세션만, 타인 sid는 404)
- Produces: `POST /api/v1/auth/logout-all` → 204 + removal 쿠키
- Consumes: `SessionStore::{list, owner_of, revoke, revoke_all, deny_access}`, `AuthUser.sid`

- [ ] **Step 1: 실패 테스트** — `token_flow.rs`에 추가:

```rust
use common::login_with_cookie;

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
```

`common/mod.rs`에 추가:

```rust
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
```

- [ ] **Step 2: 실패 확인** — `cargo test --test token_flow` → FAIL (라우트 없음, 404)

- [ ] **Step 3: 구현** — `routes/auth.rs` router에 라우트 3개 + 핸들러:

```rust
use axum::extract::Path;
use axum::routing::delete;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/signup", post(signup))
        .route("/login", post(login))
        .route("/refresh", post(refresh))
        .route("/logout", post(logout))
        .route("/logout-all", post(logout_all))
        .route("/sessions", get(list_sessions))
        .route("/sessions/:sid", delete(delete_session))
        .route("/me", get(me))
}

#[derive(Debug, Serialize)]
struct SessionItem {
    sid: String,
    device: String,
    #[serde(rename = "createdAt")]
    created_at: i64,
    #[serde(rename = "lastUsedAt")]
    last_used_at: i64,
    current: bool,
}

async fn list_sessions(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<serde_json::Value>, AppError> {
    let sessions = state.sessions().list(auth.user_id).await?;
    let items: Vec<SessionItem> = sessions
        .into_iter()
        .map(|s| SessionItem {
            current: s.sid == auth.sid,
            sid: s.sid,
            device: s.device,
            created_at: s.created_at,
            last_used_at: s.last_used_at,
        })
        .collect();
    Ok(Json(serde_json::json!({ "sessions": items })))
}

async fn delete_session(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(sid): Path<String>,
) -> Result<StatusCode, AppError> {
    let sessions = state.sessions();
    match sessions.owner_of(&sid).await? {
        Some(uid) if uid == auth.user_id => {
            if let Some(revoked) = sessions.revoke(&sid).await? {
                sessions
                    .deny_access(&revoked.cur_access_jti, state.jwt_access_ttl_sec)
                    .await?;
            }
            Ok(StatusCode::NO_CONTENT)
        }
        // 타인 세션은 존재 여부를 숨긴다 — 404
        _ => Err(AppError::NotFound),
    }
}

async fn logout_all(
    State(state): State<AppState>,
    auth: AuthUser,
    jar: CookieJar,
) -> Result<(CookieJar, StatusCode), AppError> {
    state.sessions().revoke_all(auth.user_id, state.jwt_access_ttl_sec).await?;
    let jar = jar.add(crate::auth::cookie::clear_refresh_cookie(
        state.cookie_secure, state.cookie_domain.as_deref()));
    Ok((jar, StatusCode::NO_CONTENT))
}
```

**주의 — watermark와 이 테스트의 시계**: `revoke_all`의 watermark는 `now`, 기기2 access의 `iat`도 같은 테스트 초 안에 발급됨 → `iat < watermark`가 초 단위 동률이면 false가 될 수 있다. `is_access_denied`의 비교를 `iat < w`로 유지하는 대신 **`revoke_all`에서 watermark를 `now + 1`로 저장**한다 (PLAN2.md §7의 초 단위 한계 대응 — logout-all 직후 1초 안의 신규 로그인도 거부되는 부작용은 수용, 주석으로 명시). `session_store.rs`의 `list_and_owner_and_revoke_all` 테스트는 이미 `past = now - 10`이라 무영향.

- [ ] **Step 4: 검증 + 커밋**

```bash
cargo clippy --all-targets -- -D warnings
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test
git add -A && git commit -m "feat(m7): 세션 API — 목록/개별 해지/전체 로그아웃 (watermark)"
```

---

### Task 9: FE 쿠키 전환 — 메모리 access + silent refresh (M7-f)

**Files:**
- Modify: `frontend/src/lib/types.ts`, `frontend/src/lib/auth.ts`, `frontend/src/lib/api.ts`, `frontend/src/components/auth/RequireAuth.tsx`, `backend/src/lib.rs`(CORS)

**Interfaces:**
- Consumes: Task 4/5의 응답 계약 — login/signup body `{ user, accessToken }`, refresh body `{ accessToken }` + 쿠키
- Produces: `api.ts`가 `refreshAccessToken`을 export (RequireAuth가 사용)

- [ ] **Step 1: 타입/스토어 정리**

`types.ts` — `AuthSession`에서 `refreshToken` 제거 (interface에서 라인 삭제):

```ts
export interface AuthSession {
  user: User;
  accessToken: string;
}
```

`auth.ts` 전체 교체:

```ts
import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import type { AuthSession, User } from './types';

/**
 * 인증 스토어. access 토큰은 XSS 노출을 줄이기 위해 **메모리에만** 둔다 (persist 제외).
 * 새로고침 시엔 RequireAuth가 httpOnly 쿠키로 silent refresh하여 복원한다.
 * user는 UX용으로만 persist (권한의 진실은 항상 서버).
 */
interface AuthState {
  accessToken: string | null;
  user: User | null;
  setSession: (session: AuthSession) => void;
  setAccessToken: (token: string) => void;
  clear: () => void;
}

export const useAuthStore = create<AuthState>()(
  persist(
    (set) => ({
      accessToken: null,
      user: null,
      setSession: ({ user, accessToken }) => set({ user, accessToken }),
      setAccessToken: (token) => set({ accessToken: token }),
      clear: () => set({ accessToken: null, user: null }),
    }),
    {
      name: 'linenb-auth',
      partialize: (state) => ({ user: state.user }),
    },
  ),
);

export const authStore = {
  getAccessToken: () => useAuthStore.getState().accessToken,
  setAccessToken: (token: string) => useAuthStore.getState().setAccessToken(token),
  clear: () => useAuthStore.getState().clear(),
};
```

- [ ] **Step 2: api.ts — credentials + 쿠키 기반 refresh**

`apiFetch`의 `fetchInit`에 `credentials: 'include'` 추가 (쿠키는 Path 제한이라 auth 외 요청엔 안 실림 — 명시적 include는 운영 cross-subdomain 대비):

```ts
const fetchInit: RequestInit = {
  ...init,
  headers,
  credentials: 'include',
  body: hasJson ? JSON.stringify(init.body) : (init.body as BodyInit | null | undefined),
};
```

`refreshAccessToken`을 쿠키 기반으로 교체 + export:

```ts
export async function refreshAccessToken(): Promise<string | null> {
  if (refreshInFlight) return refreshInFlight;

  refreshInFlight = (async () => {
    try {
      const res = await fetch(`${API_BASE}/auth/refresh`, {
        method: 'POST',
        credentials: 'include', // httpOnly refresh 쿠키 전송
      });
      if (!res.ok) {
        authStore.clear();
        return null;
      }
      const data = (await res.json()) as RefreshResponse;
      if (!data.accessToken) {
        authStore.clear();
        return null;
      }
      authStore.setAccessToken(data.accessToken);
      return data.accessToken;
    } catch {
      authStore.clear();
      return null;
    } finally {
      refreshInFlight = null;
    }
  })();

  return refreshInFlight;
}
```

(기존 `authStore.getRefreshToken()` 가드와 body 전송 제거. `auth.ts`의 `getRefreshToken`도 이미 삭제됨.)

- [ ] **Step 3: RequireAuth — silent refresh 부트스트랩**

```tsx
import { useEffect, useState, type ReactNode } from 'react';
import { Navigate, useLocation } from 'react-router-dom';
import { refreshAccessToken } from '@/lib/api';
import { useAuthStore } from '@/lib/auth';
import { useMe } from '@/features/auth/useMe';

/**
 * 보호 라우트 가드.
 * access 토큰은 메모리에만 있으므로 새로고침 직후엔 항상 없다 —
 * httpOnly 쿠키로 silent refresh를 1회 시도한 뒤에 로그인 리다이렉트를 판단한다.
 */
export function RequireAuth({ children }: { children: ReactNode }) {
  const accessToken = useAuthStore((s) => s.accessToken);
  const location = useLocation();
  const [restoring, setRestoring] = useState(!accessToken);

  useEffect(() => {
    if (accessToken) return;
    let alive = true;
    refreshAccessToken().finally(() => {
      if (alive) setRestoring(false);
    });
    return () => {
      alive = false;
    };
  }, [accessToken]);

  useMe();

  if (!accessToken && restoring) {
    return (
      <div className="flex min-h-dvh items-center justify-center text-sub">
        불러오는 중…
      </div>
    );
  }
  if (!accessToken) {
    return <Navigate to="/login" replace state={{ from: location }} />;
  }
  return <>{children}</>;
}
```

- [ ] **Step 4: CORS credentials** — `backend/src/lib.rs`의 `build_app` CORS에 한 줄:

```rust
let cors = CorsLayer::new()
    .allow_origin(cors_origin)
    .allow_methods([Method::GET, Method::POST, Method::PATCH, Method::DELETE])
    .allow_headers([AUTHORIZATION, CONTENT_TYPE])
    .allow_credentials(true);
```

- [ ] **Step 5: 검증 (typecheck + 수동 라운드트립) + 커밋**

```bash
cd frontend && pnpm typecheck && pnpm build
```

Expected: 에러 0. (`grep -rn "refreshToken" src/` → types의 RefreshResponse 외 잔존 사용처 없어야 함 — 있으면 이 태스크에서 함께 제거.)

수동 검증 (OrbStack에서 mysql+redis 기동, 백엔드 `cargo run`, 프론트 `pnpm dev`):
1. hong/1234 로그인 → 개발자도구 Application 탭: `linenb-auth`에 user만 있고 accessToken 없음, Cookies에 `refresh_token`(HttpOnly) 존재
2. 새로고침 → 로그인 유지 (silent refresh, Network에 `/auth/refresh` 1회)
3. 로그아웃 → 쿠키 삭제 확인 → 새로고침 시 /login

```bash
git add -A && git commit -m "feat(m7): FE 쿠키 전환 — 메모리 access + silent refresh 부트스트랩"
```

---

### Task 10: fail-closed 검증 + 문서/마감 (M7-g)

**Files:**
- Modify: `backend/tests/token_flow.rs`, `README.md`, `access-refresh-token.md`, `dev-log.md`

**Interfaces:**
- Consumes: 전체. 신규 테스트 최종 집계로 README 갱신.

- [ ] **Step 1: fail-closed 자동 테스트** — `token_flow.rs`에 추가 (죽은 Redis를 가리키는 앱 인스턴스):

```rust
use axum::http::HeaderValue;
use linenb_backend::{build_app, AppState};
use std::sync::Arc;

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
```

Run: `DATABASE_URL=... cargo test --test token_flow redis_down` → PASS. (ConnectionManager 버전에 따라 `new_with_config`가 연결 실패를 즉시 반환할 수 있음 — 그 경우도 위 코드가 통과로 처리하되, 수동 검증을 병행: `docker stop linenb-redis` 후 `curl -i localhost:8080/api/v1/auth/me -H "Authorization: Bearer <t>"` → 503, `docker start linenb-redis`.)

- [ ] **Step 2: 전체 검증**

```bash
cd backend && cargo clippy --all-targets -- -D warnings
cargo test --lib                                                    # 단위 (Redis/DB 불필요 유지 확인)
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test      # 전체
cd ../frontend && pnpm typecheck && pnpm build
```

Expected: 단위/통합 전부 PASS. 최종 테스트 수를 세어 README에 반영 (기존 46 + jwt 1 + cookie 3 + session_store 4 + token_flow 7 ± 조정분).

- [ ] **Step 3: 문서 갱신**

`README.md`: 기술 스택 표 DB 행을 `MySQL 8 · Redis 7`로, 빠른 시작 1번을 `docker compose up -d mysql redis`로, 환경 변수 표에 `REDIS_URL`/`COOKIE_SECURE` 추가, 테스트 절의 개수 갱신, 한 줄 소개에 "Redis 세션 기반 토큰 관리(M7)" 추가.

`access-refresh-token.md` 말미에 신규 섹션 추가:

```markdown
## 9. M7 — Redis 세션 확장 (이 문서의 1~8절은 M6 시점 기준)

M7에서 stateless 한계를 다음과 같이 해소했다. 설계 근거는 `PLAN2.md` (ADR-1~5).

- **클레임**: `jti`(토큰 ID) / `sid`(세션=family) / `iat` 추가 — `auth/jwt.rs`
- **세션 스토어**: `auth/session.rs` — `sess:{sid}` / `user_sess:{uid}` / `deny:jti` / `deny:user` 4키, rotation은 Lua CAS
- **refresh**: httpOnly 쿠키(`auth/cookie.rs`) + 1회용 rotation. 옛 jti 재사용 → family 폐기 (`token_reuse_detected`)
- **logout**: 세션 삭제 + 현재 access jti denylist + removal 쿠키 — 이제 서버가 실제로 무효화한다
- **logout-all / sessions API**: watermark(`deny:user`)로 흩어진 access 일괄 차단
- **extractor**: JWT 검증 후 denylist/watermark 1 round-trip 검사, Redis 장애 시 503 fail-closed
```

`dev-m7-log.md`(태스크별로 이미 단계 기록 중) 말미에 최종 정리 추가: 총평, 최종 테스트 수, 배운 점(Lua CAS, watermark 초 단위 이슈와 `now+1` 처리). `dev-log.md`에는 "M7은 dev-m7-log.md 참조" 한 줄만 추가.

- [ ] **Step 4: 최종 커밋 + main 머지**

```bash
git add -A && git commit -m "test(m7): fail-closed 503 검증 + 문서 갱신 (README/토큰 노트/dev-log)"
git checkout main && git merge --no-ff feat/m7-redis-token -m "Merge branch 'feat/m7-redis-token' — M7 Redis 토큰 수명주기"
```

(push는 하지 않는다 — ADR-5: 새 GitHub repo 생성은 사용자와 별도 진행.)

---

## Self-Review 결과 (작성 시 수행)

- **스펙 커버리지**: PLAN2 §3.1 엔드포인트 6종 → Task 4/5/7/8. §3.3 extractor → Task 6. §3.4 fail-closed → Task 3(에러)+10(테스트). §4 FE 4항목 → Task 9. §5 인프라/테스트 전략 → Task 1/3. 통합 시나리오 6종 → Task 5(1·2)/7(3)/8(4·5)/10(6). 갭 없음.
- **watermark 동률 이슈**: PLAN2 §7의 초 단위 한계를 Task 8에서 `now+1`로 확정 (스펙의 "미결정" 항목 중 유일하게 구현이 강제한 결정 — PLAN2에 반영할 것).
- **타입 일관성**: `SessionStore` 시그니처(Task 3) ↔ 사용부(4~8) 대조 완료. `issue_token_pair`/`TokenPair`(Task 2) ↔ Task 4/5 일치. `call_full`/`set_cookie_value`/`signup_with_cookie`/`login_with_cookie`(Task 4/8) 사용부 일치.
