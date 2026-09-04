# CLAUDE.md ─ 라인이웃(옆집마켓) v2 프로젝트 컨텍스트

이 파일은 **Claude Code가 세션 시작 시 자동으로 읽는** 프로젝트 안내서다.
코딩에 바로 들어갈 수 있도록 핵심만 정리했다.

## 1. 프로젝트 한 줄

같은 아파트 동·라인(예: 01라인 = 101·201·301·401·501호) 이웃 간 즉시 물품 대여 매칭 모바일 웹.
**M7에서 Redis 기반 토큰 수명주기 완비** — httpOnly refresh 쿠키, rotation + 재사용 감지, 서버측 즉시 무효화.

이 repo(`zorba1029/lineup2`, private)는 M6 시점에 동결된 `zorba1029/lineup`(= `../impl`)에서
git 이력째 분기한 후속 저장소다. **`../impl`은 수정 금지.**

## 2. 필수 참조 문서 (반드시 먼저 읽기)

1. **`./PLAN2.md`** ─ M7 설계 & ADR (현재 아키텍처의 진실).
   - ADR-1~5 (케이스 범위 / httpOnly 쿠키 / FE 범위 / **하이브리드: 세션 allowlist + access denylist** / repo 분리)
   - §2 클레임(jti/sid/iat, UUIDv7) + Redis 키 4종 · §3 API 플로우(rotation/재사용 감지/fail-closed)
   - §7 후속 항목 (미결정 + accept-as-is 이월분)
2. **`./PLAN.md`** ─ M1~M6 종합 플랜 (도메인 엔티티, MySQL DDL, REST API, 화면 12개).
3. **`./dev-m7-log.md`** ─ M7 태스크별 구현·리뷰 기록 (교훈 포함). M1~M6은 `dev-log.md`.
4. **`./access-refresh-token2.md`** ─ M7 인증 구현 위치 참조 (file:line, 수명주기 플로우,
   에러 계약, 테스트 맵). M6 stateless 시절은 `access-refresh-token.md`(역사 기록).

## 3. 기술 스택

| Layer | 의존성 |
|---|---|
| Frontend | React 18, TypeScript, Vite, Tailwind 3, React Router 6, TanStack Query 5, Zustand 4, react-hook-form, zod |
| Backend  | Rust, axum 0.7, sqlx 0.8 (mysql), **redis 0.27 (ConnectionManager)**, jsonwebtoken 9, argon2 0.5, **uuid (v7)**, **axum-extra (cookie)**, tokio, tower-http, validator, dotenvy, tracing |
| Store    | MySQL 8 (도메인) · **Redis 7 (세션/denylist — AOF 없음, 소멸 허용)** |
| 빌드     | pnpm (FE), cargo (BE) |

## 4. 디렉토리 (현재 = M7 완료, main 머지됨)

```
impl2/
├── PLAN.md / PLAN2.md / README.md / CLAUDE.md
├── dev-log.md / dev-m7-log.md / access-refresh-token.md
├── docker-compose.yml          # mysql + redis + adminer
├── .env.example
├── infra/ · aws-deploy/        # 선행 repo(lineup)에서 완료한 AWS Terraform 산출물 보존
├── backend/
│   ├── migrations/0001_init.sql       # users / requests / offers (세션은 DB에 없음 — Redis)
│   ├── tests/                  # #[sqlx::test] 통합 테스트 (라이브 MySQL root + Redis 필요)
│   │   ├── common/mod.rs       # test_app(async, 테스트별 redis prefix) / call / call_full / 쿠키 헬퍼
│   │   ├── {auth,requests,offers}_flow.rs
│   │   ├── session_store.rs    # ✅ M7 — rotation CAS/revoke/watermark/denylist (5 tests)
│   │   └── token_flow.rs       # ✅ M7 — rotation/재사용 감지/logout/세션 API/fail-closed (8 tests)
│   └── src/
│       ├── lib.rs              # build_app(state, cors) — AppState에 redis/redis_prefix/cookie 설정
│       ├── main.rs / bin/seed.rs / config.rs / db.rs / error.rs
│       ├── auth/
│       │   ├── password.rs     # argon2 hash/verify
│       │   ├── jwt.rs          # Claims { user_id, dong, line_no, kind, jti, sid, iat, exp }
│       │   ├── extractor.rs    # AuthUser — JWT 검증 후 denylist/watermark 검사 (fail-closed)
│       │   ├── session.rs      # ✅ M7 — SessionStore: Redis 키 4종의 유일한 접근 지점 (Lua CAS)
│       │   └── cookie.rs       # ✅ M7 — refresh 쿠키 빌더 (HttpOnly/SameSite=Lax/Path 한정)
│       ├── models/{user,request,offer}.rs
│       ├── routes/
│       │   ├── auth.rs         # signup/login/refresh(rotation)/logout/logout-all/sessions/me
│       │   ├── requests.rs / offers.rs
│       ├── tasks/expire.rs     # 60s interval (요청 72h 만료 — 토큰과 무관)
│       └── util/{line,category}.rs
└── frontend/src/
    ├── components/auth/RequireAuth.tsx  # ✅ M7 — silent refresh 부트스트랩 (복원 중 스피너)
    ├── components/{layout,modals,nudge,post,sheets,timer}/
    ├── routes/ · features/{auth,requests,offers}/
    └── lib/
        ├── api.ts              # apiFetch: credentials include + 401 → 쿠키 refresh(in-flight 공유) → 재시도
        ├── auth.ts             # ✅ M7 — access는 메모리 전용, persist(`linenb-auth-v2`)는 user만
        └── categories / confirm / lastSeen / nudgePool / queryKeys / time / types / validation
```

## 5. 자주 쓰는 명령어

```bash
# 0. env 준비 (1회)
cp .env.example .env && cp .env.example backend/.env

# 1. 저장소 기동 (OrbStack)
docker compose up -d mysql redis      # 3306 + 6379
docker compose up -d adminer          # http://localhost:8081 (선택)

# 2. 백엔드
cd backend
sqlx migrate run                      # (sqlx-cli 필요: cargo install sqlx-cli --no-default-features --features mysql)
cargo run --bin seed                  # 데모 계정 hong/kim/lee/park (pw 1234)
cargo run                             # http://localhost:8080
cargo clippy --all-targets -- -D warnings

# 3. 테스트 (통합은 MySQL root + 라이브 Redis 필요)
cargo test --lib                                                  # 단위 35 (DB/Redis 불필요)
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test    # 전체 64 (단위 35 + 통합 29)

# 4. 프론트엔드
cd frontend && pnpm dev               # http://localhost:5173 (/api → axum 프록시)
pnpm typecheck && pnpm build

# 5. 헬스체크
curl http://localhost:8080/readyz     # → ready (MySQL + Redis 모두 정상일 때)
```

## 6. 핵심 컨벤션

### 6.1 백엔드
- 모든 핸들러는 `Result<Json<T>, AppError>` 반환. 에러 변환은 `?` 로 통일.
- DB(SQL) 접근은 `routes/*.rs`에 inline. **단 Redis는 정반대 — 모든 Redis 명령은
  `auth/session.rs`(SessionStore) 안에만 존재한다.** 키 스키마 정합성이 생명이라 캡슐화.
  routes에서 Redis를 직접 부르는 코드를 추가하지 말 것.
- 트랜잭션(특히 `POST /offers/:id/accept`): `BEGIN; SELECT ... FOR UPDATE` 패턴.
- **권한 격리는 모든 쿼리에 강제**: `JOIN users u ... WHERE u.dong = ? AND u.line_no = ?`
- JWT 클레임: `{ user_id, dong, line_no, kind, jti, sid, iat, exp }` — jti/sid는 **UUIDv7**
  (`Uuid::now_v7()`), iat/exp는 같은 `now`에서 계산.
- `unit` 끝 두 자리에서 `line_no` 파싱: `util::line::extract("101호") → "01"`.

### 6.2 M7 인증 컨벤션 (PLAN2 ADR — 위반 금지)
- **refresh 토큰은 절대 body/localStorage에 노출하지 않는다.** httpOnly 쿠키
  (`HttpOnly; SameSite=Lax; Path=/api/v1/auth; Max-Age=refresh TTL`)로만 이동. 빌더는 `auth/cookie.rs`.
- **refresh는 1회용 (rotation).** 검증→교체는 SessionStore의 Lua CAS 안에서만 — 클라이언트측
  read-then-write 금지 (TOCTOU). 옛 jti 재사용 = 탈취 신호 → 세션 family 전체 폐기 + 401 `token_reuse_detected`.
- **fail-closed.** Redis 오류는 `From<RedisError> → ServiceUnavailable`(503)로 전파. 인증 계층에서
  Redis 실패를 삼키고 통과시키는 코드를 절대 쓰지 말 것.
- `extractor.rs`의 순수 함수 `extract()`는 Redis를 모른다 (단위 테스트 격리). 상태 검사
  (denylist/watermark)는 `from_request_parts`에만.
- 로그에 토큰 값/jti를 남기지 않는다 — user_id/sid까지만.
- 세션 무효화 2계층: 개별 = `deny:jti`(TTL≤access TTL), 전체 = `deny:user` watermark
  (`now+1` 저장 — 초 단위 동률 차단, PLAN2 §7).
- 통합 테스트는 테스트별 랜덤 `redis_prefix`(`test:{uuid}:`)로 키스페이스 격리 — DB index 방식 금지.

### 6.3 프론트엔드
- 모든 서버 상태는 TanStack Query. API 호출은 `lib/api.ts` 한 곳 (`credentials: 'include'` + 401 → 쿠키 refresh → 1회 재시도).
- **access 토큰은 메모리 전용.** Zustand persist(`linenb-auth-v2`)는 user만 저장. 새로고침 복원은
  `RequireAuth`의 silent refresh가 담당. **persist 스키마를 좁힐 땐 반드시 키 버전을 올릴 것**
  (partialize는 쓰기만 제어 — 기존 저장분이 rehydrate로 되살아난다. M7에서 실제로 겪은 Critical).
- 폼은 react-hook-form + zod. 모바일 퍼스트(`MobileShell` 480px). Tailwind 토큰은 `tailwind.config.ts`.

### 6.4 공통
- TypeScript/Rust 모두 strict. `any` / `unwrap()` 금지 (src 한정 — 테스트는 허용).
- `cargo clippy --all-targets -- -D warnings` clean이 커밋 게이트.
- 한글 UI 텍스트는 컴포넌트 인라인. 시간은 서버 ISO 8601 UTC.
- Post-M6 UI 폴리시(카테고리 칩 단일 톤, 3-tab 필터, PostCard indicator 등)는 PLAN.md·dev-log.md 참조.

## 7. 위험 포인트

| 위험 | 한 줄 대응 |
|---|---|
| 동시 accept race | `BEGIN; SELECT ... FOR UPDATE` 후 status 검증 |
| 동시 refresh race | SessionStore rotation Lua CAS — 검증·교체 원자화 |
| refresh 탈취 | rotation 1회용 + 재사용 감지 시 family 폐기 (RFC 9700) |
| 폐기된 access 잔존 | extractor가 `deny:jti` + `deny:user` watermark 검사 (≤15분 창 차단) |
| Redis 다운 | fail-closed 503 (인증 우회 불가) — `/readyz`에도 포함 |
| 전화번호 노출 | `status='matched'` 일 때만 응답 직렬화에 포함 |
| 이웃 격리 우회 | 모든 쿼리 `WHERE u.dong = ? AND u.line_no = ?` 강제 |
| 72h 만료 누락 | tokio::interval 60s task + lazy 검사 |
| FE 토큰 잔존 | localStorage에 토큰 저장 금지 — 메모리 + httpOnly 쿠키만 |

## 8. 현재 상태와 다음 phase

- **M1~M6 + M7 완료** — main 머지(`ac83efa`), 64/64 tests, clippy clean. lineup2에 push됨.
- AWS PoC 배포(Terraform: CloudFront+S3 / EC2+RDS / Route53)는 **선행 repo lineup에서 완료·검증**.
  산출물은 `infra/`·`aws-deploy/`에 보존 — 재사용 가능.
- 다음 후보 (착수 시 사용자와 확정):
  1. **PLAN2 §7 후속 항목** — refresh absolute cap(rolling 30일의 절대 상한), 유저당 세션 수 상한,
     비밀번호 변경 시 전체 무효화, accept-as-is 이월분(revoke_all TTL 가드 등)
  2. **Redis 포함 AWS 재배포** — EC2에 Redis 동거(간단) or ElastiCache(운영 정석), 쿠키
     `Secure`/`Domain` 설정 (`COOKIE_SECURE=true`, cross-subdomain 시 `COOKIE_DOMAIN=.example.com`)

### 워크플로
branch → 구현(TDD) → 리뷰 → main 머지 → push (`zorba1029/lineup2`). M7은 Subagent-Driven
Development(태스크별 구현·리뷰 에이전트 분리)로 진행했고 기록은 dev-m7-log.md에 있다.

## 9. 메모

- 카테고리 enum은 한글 그대로 DB 저장: `공구 | 주방 | 오락 | 전자기기 | 가전 | 기타`.
- request `status`: `open | matched | expired | cancelled` / offer `status`: `pending | accepted | rejected | cancelled`.
- 세션은 DB가 아니라 Redis: `sess:{sid}` HASH / `user_sess:{uid}` SET / `deny:jti:{jti}` / `deny:user:{uid}` — 전부 TTL 자멸 (백그라운드 청소 불필요).
- 본인 글에는 offer 불가 ─ 서버 강제 + UI 숨김 (이중 가드).
- 단일 단지 + (동, 라인) 격리만 ─ 다단지 멀티테넌시는 v2.
- 데모 계정: hong/kim/lee/park (pw 전부 1234, 같은 01라인).

---

막히면 PLAN2.md(인증)·PLAN.md(도메인)의 해당 절을 펴고, 진행 흐름 복기는 dev-m7-log.md → dev-log.md 순으로.
