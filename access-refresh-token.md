# 인증 토큰 구현 노트 (Access / Refresh JWT)

> **⚠️ M6 시점 문서 (역사 기록).** M7에서 인증이 Redis 세션 하이브리드로 전면 확장되어
> 이 문서의 file:line 참조와 stateless 서술은 더 이상 현재 코드와 일치하지 않는다.
> **현행 참조는 [`access-refresh-token2.md`](./access-refresh-token2.md)** — 이 문서는
> "M7 이전에 어땠고 왜 바꿨나"를 복기할 때만 유효하다.

라인이웃(옆집마켓)의 JWT 기반 인증이 **어디서 만들어지고, 어디서 검증되고, 어디서
쓰이는지**와, stateless 검증의 성공/실패 처리, 그리고 토큰 무효화 트레이드오프를
정리한 구현 참조 문서.

---

## 1. 핵심 구현부 (백엔드)

### 1.1 토큰 정의 & encode/decode — `backend/src/auth/jwt.rs`

가장 밑바닥 구현. Access/Refresh를 **하나의 `Claims` 구조체 + `kind` 필드**로 구분한다.

- `jwt.rs:9-12` — `TokenKind { Access, Refresh }` enum
- `jwt.rs:14-21` — `Claims { user_id, dong, line_no, kind, exp }`
  - `dong` / `line_no`가 토큰 안에 들어있어 **이웃 격리**를 토큰만으로 처리
    (DB 재조회 없이 이후 쿼리의 `WHERE u.dong=? AND u.line_no=?`에 그대로 사용)
- `jwt.rs:23-32` — `encode()` / `decode()`. HMAC 대칭키(`from_secret`) 방식,
  access·refresh 동일 시크릿 사용. `decode()`는 `Validation::default()`로 `exp`
  자동 검사(`leeway=0`, 시계 오차 허용 없음)
- `jwt.rs:35-37` — `exp_in(ttl)` 만료시각 계산

### 1.2 토큰 발급 (로그인 / 가입 / 갱신) — `backend/src/routes/auth.rs`

실제로 토큰을 만들어 내려주는 곳.

- `auth.rs:182-196` — `encode_token()`: `kind`에 따라 access/refresh TTL을 골라
  claims 생성
- `auth.rs:198-206` — `issue_tokens()`: **access + refresh 둘 다** 발급 → `AuthResponse`
- `auth.rs:86-138` — `signup` / `login` 핸들러가 `issue_tokens()` 호출 (두 토큰 모두 반환)
- `auth.rs:140-152` — **`refresh` 핸들러**: refresh 토큰 받아 → decode →
  `kind == Refresh` 검증 → **새 access 토큰만** 반환 (`AccessOnlyResponse`)
- `auth.rs:154-157` — `logout` 핸들러: MVP는 stateless라 서버는 **204만 반환**,
  실제 토큰 폐기는 클라이언트가 담당

### 1.3 Access 토큰 검증 (보호 라우트 진입점) — `backend/src/auth/extractor.rs`

인증이 필요한 모든 API가 핸들러에 `auth: AuthUser` 한 줄만 두면 이 검증을 강제로 통과한다.
axum이 **핸들러 본문 실행 전에** `FromRequestParts`로 `extract()`를 돌린다.

- `extractor.rs:22-37` — `Authorization: Bearer <token>` 파싱 → decode →
  **`kind == Access` 강제**(`extractor.rs:29-31`).
  refresh 토큰을 API 호출에 못 쓰게 막는 핵심 가드

### 1.4 TTL 설정 — `backend/src/config.rs:19-20`

- Access: **900초 (15분)**
- Refresh: **2,592,000초 (30일)**
- `JWT_ACCESS_TTL_SEC` / `JWT_REFRESH_TTL_SEC` env로 오버라이드 가능

---

## 2. 사용부 (프론트엔드)

### 2.1 토큰 저장 — `frontend/src/lib/auth.ts`

- Zustand + `persist` → localStorage 키 `linenb-auth`에 두 토큰 저장 (`auth.ts:25-28`)
- `auth.ts:44-49` — 컴포넌트 밖(api 래퍼)에서 쓰는
  `authStore.getAccessToken / getRefreshToken / setAccessToken / clear`

### 2.2 토큰 사용 + 자동 갱신 — `frontend/src/lib/api.ts`

- `api.ts:33-38` — 매 요청에 `Authorization: Bearer <accessToken>` 자동 주입
- `api.ts:73-105` — `refreshAccessToken()`: refresh 토큰으로 `/auth/refresh` 호출 →
  새 access 저장. **in-flight promise 공유**로 동시 401 다발 시 refresh 1번만 실행
- `api.ts:125-132` — **401 → refresh → 1회 재시도** 로직
  (`_isRetry` 가드로 무한루프 방지). refresh 실패 시 `authStore.clear()`

### 2.3 최초 세션 저장 — `frontend/src/features/auth/useLogin.ts:26-30`

로그인 성공 → `setSession(data)`로 두 토큰 + user 저장 (signup도 동일 패턴)

---

## 3. 전체 흐름 한눈에

```
로그인/가입  →  issue_tokens()  →  { accessToken, refreshToken }  →  authStore(localStorage)
                (routes/auth.rs)                                       (lib/auth.ts)

API 호출  →  Bearer accessToken  →  AuthUser extractor(kind==Access 검증)  →  핸들러
           (lib/api.ts)              (auth/extractor.rs)

access 만료(401)  →  refreshAccessToken()  →  POST /auth/refresh  →  refresh 핸들러
                    (lib/api.ts)                                     (kind==Refresh 검증 → 새 access)
                          ↓
                    새 access 저장 후 원요청 1회 재시도
```

**설계 요점**: access(15분)는 매 요청에 실려 자주 검증되고, refresh(30일)는 오직
`/auth/refresh` 한 곳에서만 쓰인다. 두 토큰의 구분은 `Claims.kind` 하나로 이루어지며,
extractor가 `kind==Access`를, refresh 핸들러가 `kind==Refresh`를 각각 강제해서
서로 못 바꿔 쓰게 막는다.

---

## 4. Stateless 검증: 성공/실패 처리

### 4.1 왜 "stateless"인가

검증에 필요한 건 **시크릿 + 토큰 자체**뿐. DB 조회도, 세션 스토어 조회도 없다.

- 서명(HMAC)은 시크릿으로 재계산해 대조 → 위변조 탐지
- 만료는 토큰 안의 `exp` 클레임을 현재시각과 비교 (`Validation::default()` 자동 검사)

토큰 안에 모든 판단 근거가 들어있어 서버는 상태를 안 든다. → EC2를 여러 대로 늘려도
세션 공유가 필요 없다(수평 확장 용이).

### 4.2 검증 경로 (서버) — `extractor.rs:22-37`

```
Authorization 헤더 있나?        없으면 → Err(Unauthorized)   [L23-26]
  ↓ 있음
"Bearer " 접두사 떼기            없으면 → Err(Unauthorized)   [L27]
  ↓
jwt::decode(secret, token)      실패 → Err(Unauthorized)     [L28]
  ↓ 성공                        (= 만료 / 서명불일치 / 시크릿틀림 / 깨진토큰 전부 여기)
kind == Access 인가?            아니면 → Err(Unauthorized)    [L29-31]
  ↓ 예
Ok(AuthUser { user_id, dong, line_no })  → 핸들러 진입
```

- **성공** → `AuthUser` 생성 → 핸들러 실행. 그 안의 `dong`/`line_no`가 이후 모든
  쿼리의 이웃 격리 `WHERE`에 그대로 사용됨
- **핵심**: 실패 사유(만료·위변조·refresh 토큰 오용 등)를 **구분하지 않고 전부
  동일하게 `AppError::Unauthorized`** 로 뭉갠다. 공격자에게 힌트를 주지 않으려는 의도

### 4.3 실패 응답 (서버) — `error.rs:39,55`

`AppError::Unauthorized` → `IntoResponse`가 변환:

```
HTTP 401 Unauthorized
{ "error": "unauthorized", "message": "unauthorized" }
```

핸들러는 아예 실행되지 않는다(extractor 단계에서 단락). 5xx만 로깅하므로 로그도 안 남는다.

### 4.4 실패 처리 (클라이언트) — `api.ts:125-132`

서버는 401만 던지고 끝. **"그다음 어떻게 할지"는 전적으로 클라이언트 몫**.
401을 받으면 blind하게 refresh를 한 번 시도한다:

```
401 수신
  └─ refreshAccessToken()  [api.ts:73-105]
       ├─ 성공(새 access 발급) → 원래 요청을 새 토큰으로 1회 재시도  [api.ts:126-128]
       │                         (_isRetry=true 가드로 무한루프 차단)
       └─ 실패(refresh도 만료/무효) → authStore.clear()  [api.ts:86]
                                      → 토큰 전부 삭제 → 에러 throw
```

refresh까지 실패해 토큰이 clear되면, 보호 라우트를 감싼 `RequireAuth`가 로그인 화면으로
리다이렉트한다.

**사용자 관점 실질 시나리오**:
- **access만 만료 (15분 경과)**: 사용자 모르게 백그라운드 refresh → 재시도 → 그냥 됨
- **refresh까지 만료 (30일 경과) / 토큰 위변조**: 강제 로그아웃 → 재로그인 요구

### 4.5 요약표

| 단계 | 위치 | 성공 | 실패 |
|---|---|---|---|
| 토큰 검증 | `auth/extractor.rs` | `AuthUser` 생성 → 핸들러 실행 | `Err(Unauthorized)` (사유 무구분) |
| 응답 변환 | `error.rs` | 정상 JSON | **401** `{error:"unauthorized"}` |
| 401 대응 | `lib/api.ts` | — | refresh 1회 → 재시도 or 강제 로그아웃 |

---

## 5. 토큰 무효화(revocation) — 언제 필요하고, 이 앱은 어떤가

### 5.1 전제

stateless JWT는 **발급되면 `exp`까지 무조건 유효**하다. 서버가 중간에 "이 토큰 무효"라고
말하려면 **어떤 상태를 들고 있어야** 한다. 그 상태를 들여서라도 무효화해야 하는 상황들:

| 상황 | 왜 즉시 무효화가 필요한가 |
|---|---|
| **비밀번호 변경/재설정** | 탈취됐을지 모를 세션을 전부 끊어야 함 ("비번 바꾸면 다른 기기 다 로그아웃"이 표준) |
| **로그아웃 (특히 공용/분실 기기)** | 진짜 로그아웃은 서버에서도 토큰을 죽여야 함 |
| **계정 정지/탈퇴/차단** | 정지된 유저가 만료 전까지 계속 API 쓰는 걸 막아야 함 |
| **권한/역할 변경** | 권한이 토큰 안에 박혀(claims) 있어 재발급 전까진 옛 권한 유지됨 |
| **탈취/이상 징후 탐지** | "낯선 기기 로그인" 후 "모든 세션 로그아웃" |
| **Refresh 토큰 재사용 탐지** | 회전(rotation)한 refresh가 두 번 쓰이면 도난 의심 → 토큰 계열(family) 폐기 |
| **"다른 기기 로그아웃" 기능** | 세션 관리 화면에서 특정 기기만 끊기 |
| **시크릿 유출** | 서명키가 샜을 때 → 키 교체 = 전원 강제 로그아웃(핵폭탄 옵션) |

한 문장: **"발급 시점의 판단이 지금은 틀렸다"** 가 된 순간들 — 권한이 바뀌었거나,
소유자가 신뢰를 철회했거나, 토큰이 도둑맞았을 때.

### 5.2 어떻게 무효화하는가 (비용 낮은 순)

1. **짧은 access TTL + 폐기 가능한 refresh** (가장 실용적, 이 앱이 이미 절반 채택)
   - access는 못 죽이지만 15분이면 만료. **무효화 지연창 = access TTL**.
     refresh만 DB에서 죽이면 이후 재발급 차단
2. **`token_version` / `tokens_valid_after` 컬럼** (가벼운 즉시 무효화)
   - users 테이블에 정수/타임스탬프 하나. 비번 변경 시 갱신. 검증 때 `claims.ver == db.ver`
     대조 → DB 조회 1회 추가되지만 "비번 바꾸면 전 기기 로그아웃"이 공짜
3. **Denylist(블랙리스트)** — Redis 등에 폐기된 `jti`(토큰ID) 저장, TTL=토큰 잔여수명.
   개별 토큰을 콕 집어 죽일 때. 요청마다 조회 1회
4. **Refresh 토큰 DB 저장 + rotation + 재사용 탐지** — 세션 관리/도난 대응의 정석
5. **서명 시크릿 교체** — 전원 강제 로그아웃 (유출 사고 시)

트레이드오프: **완전 stateless(빠름/확장 쉬움) ↔ 즉시 무효화(안전함)** 는 서로 당긴다.
현업 절충: **"access는 stateless로 짧게, refresh만 stateful로 관리"**.

### 5.3 이 앱(라인이웃)의 현재 상태

- **무효화 수단 없음**: logout은 서버가 204만 반환하고 토큰을 죽이지 않음
  (`auth.rs:154-157`). refresh도 DB에 저장 안 하고 매번 서명만 검증 (`auth.rs:140-152`)
- **무효화 지연창 = 15분** (access TTL). 유출된 access 토큰은 최대 15분간 유효
- **MVP로는 합리적**: (동,라인) 격리된 소규모 이웃 앱이고 관리자 권한/결제/민감정보가
  없어 즉시 무효화 압력이 낮음. 15분 창이 감당 가능한 위험
- **나중에 필요해지면** 가성비 1순위는 방법 2번(`token_version` 컬럼) — refresh 테이블
  전체를 만들 필요 없이, 정수 컬럼 하나 + 검증 시 대조로 "비밀번호 변경 시 전 기기
  로그아웃"을 구현할 수 있다

---

## 9. M7 — Redis 세션 확장 (이 문서의 1~8절은 M6 시점 기준)

M7에서 stateless 한계를 다음과 같이 해소했다. 설계 근거는 `PLAN2.md` (ADR-1~5).

- **클레임**: `jti`(토큰 ID) / `sid`(세션=family) / `iat` 추가 — `auth/jwt.rs`
- **세션 스토어**: `auth/session.rs` — `sess:{sid}` / `user_sess:{uid}` / `deny:jti` / `deny:user` 4키, rotation은 Lua CAS
- **refresh**: httpOnly 쿠키(`auth/cookie.rs`) + 1회용 rotation. 옛 jti 재사용 → family 폐기 (`token_reuse_detected`)
- **logout**: 세션 삭제 + 현재 access jti denylist + removal 쿠키 — 이제 서버가 실제로 무효화한다
- **logout-all / sessions API**: watermark(`deny:user`)로 흩어진 access 일괄 차단
- **extractor**: JWT 검증 후 denylist/watermark 1 round-trip 검사, Redis 장애 시 503 fail-closed
