# 인증 토큰 구현 노트 v2 (M7 — Redis 세션 하이브리드)

라인이웃(옆집마켓)의 M7 인증이 **어디서 만들어지고, 어디서 저장되고, 어디서 검증되고,
어디서 죽는지**를 정리한 구현 참조 문서. M6 시점의 stateless 구현은
[`access-refresh-token.md`](./access-refresh-token.md)(v1) 참조 — 이 문서는 그 후속이다.
설계 결정의 "왜"는 [`PLAN2.md`](./PLAN2.md)(ADR-1~5), 구현 여정은
[`dev-m7-log.md`](./dev-m7-log.md) 참조.

**한 줄 아키텍처**: refresh 토큰의 진실은 Redis 세션(allowlist — 있어야 유효),
access 토큰은 stateless 검증 + denylist/watermark 예외 차단. 각 토큰의 성격
(저빈도·장수명 vs 고빈도·단수명)에 맞는 쪽을 골라 쓴 하이브리드다.

---

## 1. 핵심 구현부 (백엔드)

### 1.1 토큰 정의 & encode/decode — `backend/src/auth/jwt.rs`

- `jwt.rs:9-12` — `TokenKind { Access, Refresh }`
- `jwt.rs:15-24` — `Claims { user_id, dong, line_no, kind, jti, sid, iat, exp }`
  - **M7 추가 3필드**: `jti`(토큰 고유 ID) / `sid`(세션 ID = rotation family) / `iat`(발급 시각)
  - `jti`/`sid`는 **UUIDv7** — ID에 발급 시각이 내장돼 로그의 jti만으로 발급 시점 역추적 가능
  - `dong`/`line_no`가 토큰 안에 있어 이웃 격리를 DB 재조회 없이 처리 (M6과 동일)
- `jwt.rs:26-35` — `encode()` / `decode()`. HS256 대칭키, `leeway = 0`(시계 오차 불허)

### 1.2 토큰 발급 — `backend/src/routes/auth.rs`

- `auth.rs:349-374` — `encode_token(state, row, kind, sid) -> (token, jti)`:
  `iat`/`exp`를 **같은 `now`에서** 계산 (서브초 어긋남 방지), jti는 `Uuid::now_v7()`
- `auth.rs:342-347` — `TokenPair { access, access_jti, refresh, refresh_jti }`
- `auth.rs:376` — `issue_token_pair()`: access + refresh 쌍 발급. **모든 발급 경로가 이걸 거침**
- `auth.rs:314-340` — `start_session()` (signup/login 공용):
  1. `sid = Uuid::now_v7()` 생성
  2. `issue_token_pair()`
  3. `SessionStore::create()` — Redis에 세션 등록 (device = User-Agent 200자 절단, `auth.rs:305`)
  4. refresh를 httpOnly 쿠키로 CookieJar에 장착
  - Redis 실패 시 `?` 전파 → 토큰이 응답으로 새지 않고 503

### 1.3 refresh 토큰 전달 — `backend/src/auth/cookie.rs` (M7 신설)

refresh는 **body에 절대 실리지 않는다**. 오직 httpOnly 쿠키로만 이동한다 (ADR-2).

- `cookie.rs:5-6` — 쿠키 이름 `refresh_token`, `Path=/api/v1/auth`(auth 엔드포인트에만 전송)
- `cookie.rs:8-22` — `build_refresh_cookie()`: `HttpOnly + SameSite=Lax + Path 한정 +
  Max-Age=refresh TTL`, `Secure`/`Domain`은 설정 조건부 (로컬 http는 Secure 없음)
- `cookie.rs:24-` — `clear_refresh_cookie()`: `make_removal()`로 즉시 만료 (로그아웃/거부 시)
- XSS 방어의 핵심: JS에서 `document.cookie`로 읽는 것 자체가 불가능
- CSRF는 `SameSite=Lax` + JSON Content-Type 강제(preflight 유발)로 방어

### 1.4 세션 스토어 — `backend/src/auth/session.rs` (M7 신설, 상태의 심장)

**Redis 명령은 이 모듈 밖에 존재하지 않는다** — 키 스키마 정합성 캡슐화.
모든 키는 `redis_prefix` 헬퍼(`session.rs:47-50`) 경유 (운영 `""`, 테스트 `test:{uuid}:`).

| 키 | 타입 | 내용 | TTL |
|---|---|---|---|
| `sess:{sid}` | HASH | user_id, cur_refresh_jti, cur_access_jti, device, created_at, last_used_at, rotations | refresh TTL (rotation 시 갱신 = rolling 30일) |
| `user_sess:{uid}` | SET | 살아있는 sid 목록 | 없음 — list()가 lazy 정리 |
| `deny:jti:{jti}` | STRING | 폐기된 access | 남은 수명 (≤15분) |
| `deny:user:{uid}` | STRING | watermark (unix ts) | access TTL (15분) |

- `session.rs:32-40` — **`ROTATE_LUA`**: EXISTS → `cur_refresh_jti` 비교 → jti 교체 +
  `rotations` HINCRBY + EXPIRE를 **한 스크립트로 원자화** (compare-and-swap).
  Redis의 Lua는 단일 스레드 실행이라 검증과 교체 사이에 끼어들 틈이 없다 — TOCTOU 원천 차단
- `session.rs:76-96` — `rotate()` → `RotateOutcome::{Ok, Reused, Gone}`.
  **Reused = 이미 회전된 옛 jti가 다시 옴 = 탈취 신호** (별도 키 없이 감지)
- `session.rs:99-121` — `revoke()`: 세션 삭제 + 그 세션의 `cur_access_jti` 반환(호출자가
  denylist 등록). 손상 해시(user_id 파싱 불가)는 해시만 제거하고 None (`session.rs:109-114`,
  최종 리뷰 수정 — `user_sess:0` 오염 방지)
- `session.rs:124-138` — `revoke_all()`: 전 세션 삭제 + watermark를 **`now+1`로** 저장
  (같은 초 발급 access까지 확실히 차단 — PLAN2 §7 확정)
- `session.rs:186-194` — `is_access_denied()`: `deny:jti` EXISTS + watermark(`iat < w`) 비교를
  **파이프라인 1 round-trip**으로

### 1.5 access 토큰 검증 — `backend/src/auth/extractor.rs`

보호 API 전부가 핸들러 인자 `auth: AuthUser` 한 줄로 이 2단계를 강제 통과한다:

- `extractor.rs:25-` — 1단계 `extract()` (**순수 함수, Redis 모름** — 단위 테스트 격리):
  Bearer 파싱 → 서명/만료/kind 검증 → `AuthUser { user_id, dong, line_no, jti, sid, iat }`
- `extractor.rs:49-53` — 2단계 `from_request_parts()`: `extract()` **성공 후에만**
  `is_access_denied()` 1회. 쓰레기 토큰은 Redis 왕복 없이 1단계에서 걸러진다
- **fail-closed**: Redis 오류는 `From<RedisError> → AppError::ServiceUnavailable`(503)로 전파
  (`error.rs`). 인증 계층이 검증 불가면 통과가 아니라 차단 — 절대 삼키지 말 것

---

## 2. 토큰 수명주기 플로우

### 2.1 로그인/가입 → 세션 탄생

`auth.rs:82(signup)/115(login)` → `start_session()` →
응답 body `{ user, accessToken }` + `Set-Cookie: refresh_token=...` + Redis `sess:{sid}` 생성.

### 2.2 refresh → rotation (매번 쌍 재발급)

`auth.rs:140-154(refresh)/156-202(refresh_inner)`:

```
쿠키의 refresh → 서명/kind 검증 → 새 TokenPair 선발급 → rotate() Lua CAS
  Ok     → 200 { accessToken } + Set-Cookie(새 refresh)   ← access/refresh 모두 새 값
  Reused → revoke(sid) + 그 access jti denylist + warn 로그 → 401 token_reuse_detected
  Gone   → 401 unauthorized  (만료/로그아웃된 세션)
```

- 토큰을 CAS **전에** 발급하지만, 실패 분기에선 pair가 drop되어 어디로도 새지 않는다
- 삭제된 유저의 유효 refresh는 401로 매핑 (`auth.rs:169-173`, 최종 리뷰 수정)
- 401 계열엔 removal 쿠키 동봉, 503(Redis 다운)은 쿠키 보존 (`auth.rs:140-154`의 outer match)
- **재사용 감지의 의미 (RFC 9700)**: rotation이 refresh를 1회용으로 만들었으므로, 탈취범과
  정상 사용자 중 늦게 쓰는 쪽이 반드시 옛 jti를 낸다. 이 순간이 유일한 검출 기회이고, 누가
  범인인지 서버는 모르므로 **family(sid) 전체를 폐기**한다. 정상 사용자는 재로그인 1회로 복구

### 2.3 로그아웃 → 서버측 즉시 무효화 (M6의 no-op에서 교체)

`auth.rs:204-224` — 인증 강제 없음(만료 access로도 가능), **항상 204 (멱등)**:
쿠키의 refresh로 세션 식별 → `revoke(sid)` + `cur_access_jti` denylist(≤15분 창 차단) +
removal 쿠키. decode 오류는 조용히 삼키되(관용) Redis 오류는 503(fail-closed) — 에러 비대칭이 핵심.

### 2.4 멀티 디바이스 — 세션 API (M7 신설)

- `auth.rs:249-265` — `GET /auth/sessions`: 목록 + `current`(검증된 `auth.sid` 비교 — 클라이언트 값 아님)
- `auth.rs:267-285` — `DELETE /auth/sessions/:sid`: **본인 세션만**. 타인/없는 sid는 동일하게
  404 (존재 은닉). 삭제 세션의 access 즉시 denylist
- `auth.rs:287-` — `POST /auth/logout-all`: `revoke_all()` — watermark 한 줄로 흩어진 전
  기기의 access를 일괄 차단 (jti 수집 불필요)

### 2.5 에러 계약 요약

| 상황 | 응답 | 쿠키 |
|---|---|---|
| 서명 불량/만료/kind 불일치/세션 Gone | 401 `unauthorized` | removal |
| 옛 refresh 재사용 (탈취 신호) | 401 `token_reuse_detected` + family 폐기 | removal |
| 폐기된 access로 보호 API | 401 `unauthorized` | — |
| Redis 다운 | **503 `service_unavailable`** (fail-closed) | 보존 |
| 타인 세션 DELETE | 404 `not_found` (존재 은닉) | — |

---

## 3. 프론트엔드 — 토큰이 어디에도 저장되지 않는 구조

- `lib/auth.ts:31` — Zustand persist 키 **`linenb-auth-v2`**, `partialize`는 **user만** 저장.
  access 토큰은 메모리 전용 — localStorage에 토큰이 존재한 적이 없는 상태가 불변식
- `lib/auth.ts:6` — 모듈 로드 시 v1 키(`linenb-auth`) 무조건 삭제. **교훈**: partialize는
  쓰기만 제어한다 — 스키마를 좁힐 땐 키 버전을 올리지 않으면 기존 저장분(토큰 포함)이
  rehydrate로 되살아난다 (M7 리뷰가 잡은 Critical, 두 겹 방어로 해소)
- `lib/api.ts:73-101` — `refreshAccessToken()`: 쿠키 기반(`credentials: 'include'`),
  **in-flight 공유**(`api.ts:71`) — 동시 401이 몇 개든 실제 refresh HTTP는 1회
- `lib/api.ts` — `apiFetch`: 401 → refresh → `_isRetry` 가드로 1회만 재시도
- `components/auth/RequireAuth.tsx:15-30` — **silent refresh 부트스트랩**: 새로고침으로
  메모리 access가 사라지면 쿠키로 1회 복원 시도 (복원 중 스피너, 실패 시 /login).
  "새로고침해도 로그인 유지"가 localStorage 없이 성립하는 이유

---

## 4. stateless(v1) 대비 트레이드오프

| | M6 stateless | M7 하이브리드 |
|---|---|---|
| 로그아웃 | 클라이언트만 폐기 (서버 204 no-op) | 서버가 세션 삭제 + access denylist |
| refresh 탈취 | 30일간 무제한 사용 가능 | 1회용 rotation + 재사용 감지 → family 폐기 |
| 기기 파악 | 불가 | 세션 목록/개별 해지/전체 로그아웃 |
| refresh 보관 | localStorage (XSS 노출) | httpOnly 쿠키 (JS 접근 불가) |
| 보호 API 비용 | JWT 검증만 (CPU) | + Redis 1 round-trip (sub-ms) |
| 인프라 의존 | MySQL만 | + Redis — **다운 시 인증 전체 503** (의도된 fail-closed) |
| 만료 청소 | 불필요 | 불필요 (모든 키 TTL 자멸, `user_sess`만 lazy) |

잃은 것은 "Redis 없이도 도는 인증"이고, 얻은 것은 토큰 수명주기의 통제권 전부다.

---

## 5. 테스트 맵 (64 = 단위 35 + 통합 29)

| 파일 | 커버 |
|---|---|
| `jwt.rs` / `extractor.rs` / `cookie.rs` (단위) | 클레임 왕복, 2단계 검증 순수부, 쿠키 속성 |
| `tests/session_store.rs` (5) | rotate ok/reused/gone, revoke 멱등+손상 가드, watermark, denylist |
| `tests/token_flow.rs` (8) | rotation 쌍 재발급, 재사용→family 전멸, logout 3단계, 세션 API 2종, 삭제 유저 401, **Redis 다운 503** |
| `tests/auth_flow.rs` (6) | 가입/로그인 + Set-Cookie **와이어 속성 단언** (빌더 테스트만으론 부족 — M7 교훈) |

실행: `DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test` (라이브 MySQL root + Redis 필요).
테스트별 랜덤 `redis_prefix`로 키스페이스 격리 (병렬 안전).
