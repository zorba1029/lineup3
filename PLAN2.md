# PLAN2.md — Redis 기반 Access/Refresh 토큰 전체 케이스 처리 (설계 & ADR)

> **상태**: 설계 확정 (구현 전) · 2026-07-16
> **선행 문서**: [`PLAN.md`](./PLAN.md) (M1~M6), [`access-refresh-token.md`](./access-refresh-token.md) (현재 stateless 구현 참조)
> **작업 위치**: `impl2/` — `impl/`은 동결, 이 확장은 impl2에서만 진행

이 문서는 기존 stateless JWT 인증을 Redis 기반 세션 관리로 확장하는 결정 기록(ADR)과
상세 설계를 담는다. "무엇을 만들었나"는 코드와 `access-refresh-token.md`가 답하고,
"왜 이렇게 만들었나"는 이 문서가 답한다.

---

## 0. 배경 — 현재 구현의 한계

M2에서 구현한 JWT 인증은 의도적으로 **완전 stateless**다. 서버는 토큰을 발급만 하고
기억하지 않는다. 그 대가로 다음이 불가능하다:

| # | 한계 | 현재 코드 |
|---|---|---|
| 1 | 로그아웃해도 refresh 토큰이 30일간 유효 (서버는 204만 반환) | `backend/src/routes/auth.rs:154-157` |
| 2 | refresh 토큰이 30일 내내 동일 — 탈취되면 만료까지 무제한 사용 가능 | `auth.rs:140-152` (access만 재발급) |
| 3 | 토큰에 고유 ID(`jti`)가 없어 개별 토큰을 추적·폐기할 방법 자체가 없음 | `auth.rs`의 `Claims` (`jwt.rs:14-21`) |
| 4 | 세션 개념이 없어 "어떤 기기에서 로그인 중인지" 서버가 모름 | — |
| 5 | refresh 토큰이 localStorage에 저장 — XSS 한 방에 30일짜리 토큰 탈취 | `frontend/src/lib/auth.ts:19-39` |

> **[JWT 개념] stateless의 본질적 트레이드오프.**
> JWT의 서명 검증은 "이 토큰은 우리 서버가 발급했고 변조되지 않았다"만 보장한다.
> "이 토큰이 **아직도 유효해야 하는가**"(로그아웃했는가, 탈취됐는가)는 서명으로 알 수 없다
> — 그건 발급 이후에 생긴 **상태**이기 때문이다. 즉 무효화(revocation)를 하려면 어딘가에
> 상태를 둬야 하고, 그 순간 순수 stateless는 포기된다. 이번 확장의 핵심은 "상태를 **최소한만,
> 빠른 저장소(Redis)에** 두고 stateless의 장점(대부분의 요청에서 DB 불필요)을 유지"하는 것이다.

---

## 1. 결정 기록 (ADR)

### ADR-1. 처리 케이스 범위 — 4개 전부

- **상태**: 승인 (2026-07-16)
- **결정**: 다음 4개 케이스를 모두 구현한다.
  1. **서버측 로그아웃 무효화** — 로그아웃 즉시 refresh 토큰 사용 불가
  2. **Refresh rotation + 재사용 감지** — refresh마다 새 토큰 발급, 옛 토큰 재사용 시 세션 계열 전체 폐기
  3. **멀티 디바이스 세션 관리** — 기기별 세션 목록 조회 / 개별 해지 / 전체 로그아웃 (백엔드 API)
  4. **Access 토큰 즉시 무효화** — 로그아웃·강제 종료 시 남은 수명(≤15분)의 access도 차단
- **근거**: 학습 목적의 "모든 케이스 제대로" — 4개가 실서비스 토큰 수명주기의 완전집합에 가깝다.
- **결과**: 순수 denylist만으로는 ②③이 불가능하므로 아키텍처가 하이브리드(ADR-4)로 결정된다.

### ADR-2. Refresh 토큰 전달 — httpOnly 쿠키

- **상태**: 승인 (2026-07-16)
- **맥락**: 현재는 localStorage 저장 + JSON body 전송. XSS 발생 시 30일짜리 refresh 토큰이 그대로 노출된다.
- **결정**: refresh 토큰을 `httpOnly + Secure + SameSite=Lax` 쿠키로 발급·전달한다.
  - `Path=/api/v1/auth` — auth 엔드포인트에만 쿠키가 실리도록 한정
  - `Max-Age` = refresh TTL (30일)
  - `Secure`는 운영에서만 (`COOKIE_SECURE` env, 로컬 http는 false)
- **근거**: 실서비스 표준. httpOnly 쿠키는 JS에서 접근 자체가 불가능해 XSS로 탈취할 수 없다.
  쿠키의 부작용(브라우저 자동 전송 → CSRF)은 `SameSite=Lax`(cross-site POST에 쿠키 미전송) +
  JSON Content-Type 강제(CORS preflight 유발)로 방어한다.
- **결과**:
  - `AuthResponse`에서 `refreshToken` 필드 제거 (body에 노출 안 함)
  - FE는 access 토큰만 다루며, **메모리에만** 보관 (localStorage persist 제거)
  - 새로고침 시 쿠키로 silent refresh하여 세션 복원
  - 로컬 개발은 vite proxy(same-origin)라 추가 설정 불필요. AWS 배포 시 FE/API를 같은 루트
    도메인의 서브도메인으로 두고 `Domain` 속성 지정 (예: `app.x.com` / `api.x.com` + `Domain=.x.com`)

### ADR-3. 프론트엔드 범위 — 인증 플로우 전환만

- **상태**: 승인 (2026-07-16)
- **결정**: 세션 관리(기기 목록/개별 해지) UI는 만들지 않는다. 해당 기능은 백엔드 API +
  통합 테스트로만 검증한다. FE 변경은 쿠키 방식 전환에 필요한 최소한(§7)으로 한정.
- **근거**: 이번 확장의 학습 대상은 토큰 수명주기이지 UI가 아니다. YAGNI.

### ADR-4. 아키텍처 — 하이브리드 (세션 allowlist + access denylist)

- **상태**: 승인 (2026-07-16)
- **맥락**: 세 가지 후보를 비교했다.
  | 후보 | 요약 | 판정 |
  |---|---|---|
  | A. 하이브리드 | refresh는 Redis 세션(allowlist)으로 관리, access는 denylist로 예외 차단 | **채택** |
  | B. 순수 denylist | 발급은 stateless 유지, 폐기된 jti만 블랙리스트 | 탈락 — 세션 목록·재사용 감지 불가 (ADR-1 ②③ 미충족) |
  | C. Opaque 토큰 전면 세션 | JWT를 버리고 랜덤 토큰 + Redis가 유일한 진실 | 탈락 — "JWT 확장" 학습 목표와 다른 노선 (방식 자체는 실무에서 유효) |
- **결정**: A. refresh 토큰의 유효성은 Redis 세션 존재 + 현재 jti 일치로 판정(allowlist),
  access 토큰은 기본 stateless 검증 + denylist/watermark 예외 차단.
- **근거**: OAuth 2.0 Security BCP(RFC 9700)가 권고하는 rotation + reuse detection 패턴
  그대로이며, 선택한 4개 케이스가 전부 자연스럽게 구현된다. access의 hot path는 Redis 조회
  1회(sub-ms)만 추가되어 성능 특성도 유지된다.

> **[JWT 개념] allowlist vs denylist.**
> - **allowlist(화이트리스트)**: "살아있는 것의 목록". 목록에 **있어야** 유효. 세션이 자연스럽게
>   표현되지만 모든 검증이 저장소를 거친다. → 빈도가 낮고 수명이 긴 **refresh**에 적합.
> - **denylist(블랙리스트)**: "죽인 것의 목록". 목록에 **없어야** 유효. 저장량이 적고 기본 경로가
>   stateless지만 "무엇이 살아있나"는 모른다. → 빈도가 높고 수명이 짧은 **access**에 적합.
> 하이브리드는 각 토큰의 성격에 맞는 쪽을 골라 쓰는 것이다.

### ADR-5. 저장소 분리 — impl2는 신규 git repo

- **상태**: 승인 (2026-07-16)
- **맥락**: impl2는 impl에서 git 이력째 복사되어 origin이 동일한 `zorba1029/lineup`을
  가리키고 있었다. 실수로 push하면 동결된 impl의 원격 저장소가 오염된다.
- **결정**: M1~M6 커밋 이력은 보존하되 **origin을 제거**했다 (2026-07-16). 첫 push 시점에
  새 GitHub repo를 만들어 origin으로 등록한다 (repo 이름은 그때 결정).
- **결과**: impl(lineup repo)과 impl2는 이력만 공유하는 완전 독립 저장소다.
  → 2026-07-17 **`zorba1029/lineup2`(private) 생성·origin 연결 완료.** 주요 지점(각 태스크
  리뷰 승인)마다 push한다.

---

## 2. 설계 §1 — 토큰 클레임 확장 + Redis 데이터 모델

### 2.1 JWT 클레임 (`backend/src/auth/jwt.rs`)

```rust
pub struct Claims {
    pub user_id: u64,
    pub dong: String,
    pub line_no: String,
    pub kind: TokenKind,   // 기존 — Access | Refresh
    pub jti: String,       // 신규 — 토큰 고유 ID (UUIDv7). 개별 추적/폐기의 열쇠
    pub sid: String,       // 신규 — 세션 ID (UUIDv7). 이 토큰이 속한 기기 세션 = rotation family
    pub iat: i64,          // 신규 — 발급 시각(unix). user-level 강제 로그아웃 watermark 비교용
    pub exp: i64,          // 기존 — 만료 시각
}
```

access/refresh 모두 동일 구조. `sid`가 rotation family 식별자를 겸한다 (별도 family 키 불필요).

> **[JWT 개념] jti / iat / sid.**
> `jti`(JWT ID)와 `iat`(issued at)는 RFC 7519 표준 클레임이다. `jti`가 없으면 "그 토큰"을
> 지칭할 방법이 없어 개별 폐기가 원천 불가능하다. `iat`는 "언제 발급됐나"로, 특정 시각 이전
> 발급분을 일괄 무효화하는 watermark 패턴의 기준이 된다. `sid`는 비표준이지만 관용적으로
> 널리 쓰이는 세션 바인딩 클레임이다.

### 2.2 Redis 키 4종

| 키 | 타입 | 내용 | TTL |
|---|---|---|---|
| `sess:{sid}` | HASH | `user_id`, `cur_refresh_jti`, `cur_access_jti`, `device`(User-Agent 원문), `created_at`, `last_used_at`, `rotations` | refresh TTL 30일 — rotation 시 갱신 (rolling) |
| `user_sess:{user_id}` | SET | 이 유저의 살아있는 sid 목록 | 없음 — 목록 조회 시 죽은 sid lazy 정리 |
| `deny:jti:{jti}` | STRING `"1"` | 폐기된 access 토큰 | 해당 토큰의 남은 수명 (≤15분) |
| `deny:user:{user_id}` | STRING (unix ts) | watermark — "이 시각 이전 발급 access 전부 거부" | access TTL (15분) |

**설계 포인트:**

1. **재사용 감지에 별도 키가 필요 없다.** refresh 요청 → `sess:{sid}` 조회:
   - 세션 있음 + jti == `cur_refresh_jti` → 정상, rotation 진행
   - 세션 있음 + jti 불일치 → **이미 회전된 옛 토큰 = 탈취 신호** → 세션(family) 폐기
   - 세션 없음 → 만료/로그아웃된 세션. 단순 401
2. **`deny:user` watermark가 전체 기기 로그아웃을 해결한다.** 흩어진 기기들의 access jti를
   일일이 수집하는 대신 "iat < watermark면 거부" 비교 한 줄. access TTL이 15분이므로 watermark
   자체도 15분 뒤 자연 소멸.
3. **만료 청소가 공짜다.** 모든 키가 TTL로 소멸 — `tasks/expire.rs` 같은 백그라운드 정리 불필요.
   유일한 예외인 `user_sess` SET은 세션 목록 조회 시 lazy 정리.

> **[JWT 개념] refresh token rotation과 재사용 감지 (OAuth 2.0 Security BCP).**
> rotation은 refresh 토큰을 **1회용**으로 만든다. 사용 즉시 새 토큰으로 교체되므로, 탈취범과
> 정상 사용자 중 **늦게 쓰는 쪽이 반드시 "이미 회전된 옛 토큰"을 내게 된다**. 이 순간이
> 유일한 탈취 검출 기회이며, 어느 쪽이 정상인지 서버는 구분할 수 없으므로 **해당 세션 계열
> 전체를 폐기**하는 것이 표준 대응이다 (정상 사용자는 재로그인 1회로 복구, 탈취범은 차단).

---

## 3. 설계 §2 — API 플로우

### 3.1 엔드포인트 변경/신설 (`/api/v1/auth`)

| 엔드포인트 | 변경 | 동작 |
|---|---|---|
| `POST /signup`, `POST /login` | 변경 | 세션 생성(`sess:{sid}` + `user_sess` 등록, device=User-Agent) → access는 body, refresh는 `Set-Cookie`. body에서 `refreshToken` 제거 |
| `POST /refresh` | 변경 | 쿠키에서 refresh 읽음 → 서명/만료/kind 검증 → 세션 검증 + **rotation** (access·refresh 모두 재발급, 쿠키 갱신) → body는 `accessToken`만. 재사용 감지 시 세션 폐기 + 401 + 쿠키 삭제 |
| `POST /logout` | 변경 | 쿠키의 refresh로 세션 식별 → 세션 삭제 + `cur_access_jti`를 denylist 등록 + 쿠키 삭제. 204 (access 만료 상태여도 동작해야 하므로 인증 강제 안 함 — 쿠키만으로 처리) |
| `POST /logout-all` | 신설 | 인증 필요. `user_sess` 순회 → 전 세션 삭제 + `deny:user` watermark 설정. 204 |
| `GET /sessions` | 신설 | 인증 필요. 내 세션 목록 — `sid`, `device`, `created_at`, `last_used_at`, `current`(현재 요청의 sid와 비교). 죽은 sid lazy 정리 |
| `DELETE /sessions/:sid` | 신설 | 인증 필요. **본인 세션만** 삭제 (세션의 user_id 대조). 해당 세션의 `cur_access_jti` denylist 등록. 204 |

### 3.2 refresh rotation 흐름 (핵심 경로)

```
클라이언트                          axum                                Redis
    │  POST /auth/refresh              │                                   │
    │  Cookie: refresh=<JWT>           │                                   │
    ├─────────────────────────────────→│                                   │
    │                                  │ 1. JWT 서명/만료/kind 검증           │
    │                                  │ 2. rotation Lua script ──────────→│
    │                                  │    [atomic] sess:{sid} 조회        │
    │                                  │    - 없음        → "gone"          │
    │                                  │    - jti 불일치   → "reused"        │
    │                                  │    - 일치        → cur_*_jti 교체,  │
    │                                  │      last_used_at/rotations 갱신,  │
    │                                  │      TTL 연장 → "ok"               │
    │                                  │←──────────────────────────────────│
    │  ok:     200 {accessToken}       │ 3-a. 새 access/refresh 발급         │
    │          Set-Cookie: refresh=new │                                   │
    │  gone:   401 + 쿠키 삭제           │ 3-b. —                            │
    │  reused: 401 + 쿠키 삭제           │ 3-c. 세션 삭제 + cur_access_jti     │
    │←─────────────────────────────────│      denylist + user_sess 제거     │
```

**동시성**: 검증→교체를 **Lua script 하나로 원자화**한다 (compare-and-swap). 여러 탭이 동시에
refresh하면 정확히 한 요청만 성공하고 나머지는 jti 불일치가 된다. 이를 정상 race로 봐주는
grace period를 두는 서비스도 있으나, 이 앱은 FE의 in-flight refresh 공유(`api.ts:71-105`)가
동시 refresh 자체를 막고 있으므로 서버는 엄격하게 **"jti 불일치 = reused"로 통일**한다
(이중 방어에서 서버가 엄격한 쪽을 맡는다).

### 3.3 Access 토큰 검증 확장 (`auth/extractor.rs`)

```
1. JWT 서명/만료/kind 검증 (기존, CPU만)
2. Redis 파이프라인 1 round-trip:
   - EXISTS deny:jti:{jti}        → 있으면 401
   - GET deny:user:{user_id}      → 있고 iat < watermark면 401
```

`AuthUser`에 `jti`, `sid`, `iat`를 추가해 로그아웃/세션 API가 사용한다.
extractor가 async Redis 조회를 하게 되므로 `FromRequestParts` 구현이 `state.redis`를 사용한다.

### 3.4 에러 처리 / 장애 모드

- **Redis 다운 시 fail-closed.** 인증 계층이 검증 불가면 통과가 아니라 차단이 정석
  (fail-open이면 Redis 장애 = 전체 무효화 우회). `AppError::ServiceUnavailable`(503) 신설.
- `/readyz`에 Redis `PING` 추가 (MySQL과 동일하게 준비 상태에 포함).
- 재사용 감지는 일반 401과 구분되는 에러 코드 `token_reuse_detected`를 응답 body에 포함
  (FE 동작은 동일하게 로그인 화면행, 로그/학습 관찰용 구분).

---

## 4. 설계 §3 — 프론트엔드 변경 (`frontend/src/lib`)

| 파일 | 변경 |
|---|---|
| `auth.ts` | `refreshToken` 필드 제거. `accessToken`을 **persist 대상에서 제외** (메모리만, `partialize`에서 `user`만 유지) |
| `api.ts` | `refreshAccessToken()`: body 제거, `credentials: 'include'`로 쿠키 전송. 401 → refresh → 재시도 구조는 유지 |
| 부팅 시퀀스 | 앱 시작 시 access 토큰이 없으면(새로고침) silent refresh 1회 시도 → 성공 시 세션 복원, 실패 시 로그인 화면. **`RequireAuth`에서 처리** (보호 라우트 진입이 곧 세션 필요 시점이므로 — 로딩 중엔 스피너) |
| `features/auth` | `useLogout`: 서버 호출 후 스토어 clear (기존 동일). 로그인/가입 응답 타입에서 `refreshToken` 제거 |

로컬 개발은 vite proxy(same-origin)라 `credentials` 설정만으로 동작. CORS 설정(`lib.rs`)에
`allow_credentials(true)` 추가 필요 (운영 cross-subdomain 대비).

---

## 5. 설계 §4 — 인프라 / 의존성 / 설정

### 5.1 docker-compose (OrbStack)

```yaml
redis:
  image: redis:7-alpine
  container_name: linenb-redis
  ports: ["6379:6379"]
  healthcheck: { test: ["CMD", "redis-cli", "ping"], interval: 5s, timeout: 3s, retries: 12 }
```

`--appendonly` 미사용 — 세션은 소멸 허용 데이터(재로그인으로 복구)이므로 영속화 불필요.
**주의**: `impl/`의 compose와 컨테이너명·포트가 겹치므로 (`linenb-mysql`, 3306) 두 프로젝트를
동시에 띄우지 않는다. impl2 전용 작업 중에는 impl 쪽 컨테이너를 내린다.

### 5.2 백엔드 의존성 (`Cargo.toml` 추가)

| crate | 용도 |
|---|---|
| `redis` (features: `tokio-comp`, `connection-manager`) | 비동기 Redis 클라이언트. `ConnectionManager`가 재연결 처리 |
| `uuid` (v4) | jti / sid 생성 |
| `axum-extra` (features: `cookie`) | `CookieJar` — Set-Cookie 발급/추출 |

새 모듈: `backend/src/auth/session.rs` — Redis 키 접근을 한 곳에 모은 세션 스토어
(`create / rotate(Lua) / revoke / revoke_all / list / deny_access / is_access_denied`).
routes에 Redis 명령을 흩뿌리지 않는다 (기존 "SQL은 routes에 inline" 컨벤션과 달리, Redis는
키 스키마 정합성이 생명이라 단일 모듈로 캡슐화).

### 5.3 설정 (`config.rs` / `.env.example`)

| 변수 | 기본값 | 설명 |
|---|---|---|
| `REDIS_URL` | `redis://localhost:6379` | 세션/denylist 저장소 |
| `COOKIE_SECURE` | `false` (로컬) | 운영에선 `true` 필수 |
| `COOKIE_DOMAIN` | (없음) | 운영 cross-subdomain 시 지정 (예: `.example.com`) |

### 5.4 테스트 전략

- 기존 `#[sqlx::test]` 패턴 유지 (per-test MySQL DB). Redis는 **테스트별 랜덤 key prefix**로
  격리 (`test:{uuid}:sess:...`) — DB index(0~15) 방식은 병렬 테스트에서 충돌하므로 배제.
  `AppState`에 key prefix를 넣어 세션 스토어가 모든 키에 접두어를 붙이는 구조.
- 단위 테스트(TDD, DB/Redis 불필요): 클레임 직렬화, 쿠키 빌더, watermark 비교 로직.
- 통합 시나리오 (전부 신규):
  1. login → refresh → **rotation 확인** (옛 쿠키 ≠ 새 쿠키, 세션 rotations 증가)
  2. rotation 후 **옛 refresh 재사용 → 401 `token_reuse_detected` + 세션 소멸** → 새 refresh도 거부
  3. logout → refresh 401 + **폐기된 access로 보호 API 401** (denylist)
  4. 두 기기 login → `GET /sessions` 2건 + `current` 표시 → `DELETE /sessions/:sid` → 그 기기만 401
  5. `POST /logout-all` → 두 기기 모두 refresh/access 거부 (watermark)
  6. Redis 정지 상태에서 보호 API → 503 (fail-closed)
- 기존 46개 테스트는 그대로 통과해야 함 (auth_flow는 쿠키 방식으로 수정).

---

## 6. 마일스톤 개요 (상세 계획은 writing-plans에서)

| 단계 | 내용 |
|---|---|
| M7-a | 인프라 — compose redis, `REDIS_URL`, ConnectionManager, `/readyz` 확장 |
| M7-b | 클레임 확장(jti/sid/iat) + `auth/session.rs` 세션 스토어 (TDD) |
| M7-c | 쿠키 전환 + login/signup 세션 생성 + refresh rotation (Lua) |
| M7-d | 재사용 감지 + logout 무효화 + extractor denylist/watermark |
| M7-e | 세션 API (`GET /sessions`, `DELETE /sessions/:sid`, `POST /logout-all`) |
| M7-f | FE 전환 (메모리 access + silent refresh) |
| M7-g | 통합 테스트 시나리오 6종 + `access-refresh-token.md` 갱신 + dev-log |

기존 워크플로 유지: `feat/m7-redis-token` 브랜치에서 작업.
저장소는 ADR-5에 따라 신규 repo로 분리 — origin 제거 완료, 첫 push 전에 새 GitHub repo 생성.

---

## 7. 미결정 / 후속 항목

- **refresh absolute cap**: 현재는 rolling 30일만 (계속 쓰면 무기한 연장). 실서비스는 보통
  절대 상한(예: 90일)을 병행 — 필요 시 세션 `created_at` 기준 비교 한 줄로 추가 가능.
- **유저당 세션 수 상한** (예: 20개 초과 시 최오래된 세션 축출) — 어뷰징 방어. 후속.
- **비밀번호 변경 시 전체 세션 무효화** — 현재 앱에 비밀번호 변경 기능 자체가 없음.
  생기면 `logout-all`과 동일 메커니즘(`deny:user` watermark + 전 세션 삭제) 재사용.
- **CSRF 토큰(double-submit)**: `SameSite=Lax` + JSON 강제로 현 구조에선 충분하다고 판단.
  쿠키 범위를 넓히게 되면 재검토.
- ~~watermark 초 단위 동률~~ → **확정 (2026-07-16, 구현 계획 수립 중)**: `revoke_all`의
  watermark를 `now+1`로 저장해 같은 초에 발급된 access도 확실히 차단한다. logout-all 직후
  1초 안의 신규 로그인이 거부될 수 있는 부작용은 수용 (재시도로 즉시 복구).
- ~~jti/sid UUID 버전~~ → **확정 (2026-07-17)**: UUIDv4 대신 **UUIDv7** (`Uuid::now_v7()`).
  Redis 키 용도라 정렬성 이득은 없지만, ID에 발급 시각이 내장돼 로그의 jti만으로 발급
  시점을 역추적할 수 있고(디버깅), RFC 9562 이후 신규 시스템 표준이다. 보안은 중립 —
  JWT가 서명되므로 jti 추측은 무의미하고 발급 시각은 이미 `iat`로 공개된다.
- **최종 리뷰(2026-07-17) accept-as-is 이월**: revoke_all TTL `.max(1)` 가드(설정값이라 실질 무해),
  revoke doc의 멱등성 표현(순차 한정), logout denylist TTL=전체 access TTL(보수적),
  logout kind!=Refresh 분기 테스트 미커버. 필요 시 후속 처리.
