# Access / Refresh Token 수명주기 — 시퀀스 다이어그램

라인이웃(lineup2) M7 구현 기준. 각 다이어그램의 참여자는 실제 코드 모듈에 대응한다:

| 참여자 | 실제 코드 |
|---|---|
| **Browser** | `frontend/src/lib/api.ts` (apiFetch) · `lib/auth.ts` (메모리 store) · `RequireAuth.tsx` |
| **axum** | `routes/auth.rs` (핸들러) · `auth/extractor.rs` (AuthUser) · `auth/cookie.rs` |
| **Redis** | `auth/session.rs` (SessionStore — Redis 명령의 유일한 접근 지점) |
| **MySQL** | users / requests / offers (세션은 DB에 없음) |

표기 약속: `AT` = access token(15분, HS256, 메모리 전용), `RT` = refresh token(30일, httpOnly 쿠키 `Path=/api/v1/auth`).
`jti` = 토큰 개별 ID, `sid` = rotation을 관통하는 세션 family ID (둘 다 UUIDv7).

---

## Case 1 · 로그인 — 최초 발급

두 토큰이 **서로 다른 채널**로 내려가는 것이 핵심이다. AT는 응답 body(→ JS 메모리), RT는 `Set-Cookie`(→ JS가 접근 불가).

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant A as axum<br/>(routes/auth.rs)
    participant M as MySQL
    participant R as Redis<br/>(SessionStore)

    B->>A: POST /api/v1/auth/login<br/>{ username, password }
    A->>M: SELECT user WHERE username = ?
    M-->>A: user row (argon2 hash 포함)
    A->>A: argon2 verify(password, hash)
    Note over A: sid, refresh_jti, access_jti = UUIDv7 생성<br/>iat/exp는 같은 now에서 계산
    A->>R: create(sid, user_id, refresh_jti, access_jti, device, TTL=30d)
    Note over R: sess:{sid} HASH 생성 (allowlist)<br/>user_sess:{uid} SET에 sid 추가<br/>EXPIRE 30일 — TTL 자멸
    R-->>A: OK
    A-->>B: 200 { access_token, user }<br/>Set-Cookie: refresh=RT₁<br/>HttpOnly · SameSite=Lax<br/>Path=/api/v1/auth · Max-Age=30d
    Note over B: AT → Zustand 메모리에만<br/>(persist에는 user만 — linenb-auth-v2)<br/>RT → 브라우저 쿠키 저장소 (JS 접근 불가)
```

> **왜 채널을 나누나** — AT는 매 요청 노출되므로 짧게 살고, XSS로 훔쳐도 15분짜리다.
> RT는 httpOnly라 XSS로 못 읽고, `Path` 한정이라 refresh 엔드포인트 외에는 아예 전송되지 않는다.

---

## Case 2 · 일반 API 요청 — stateless 경로 (+ denylist 1왕복)

매 요청마다 도는 **가장 뜨거운 경로**. ①은 I/O가 전혀 없고, ②의 Redis 1왕복이 "즉시 무효화"를 사기 위해 지불하는 유일한 비용이다.

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant E as axum<br/>(extractor.rs)
    participant R as Redis<br/>(SessionStore)
    participant H as axum<br/>(routes/requests.rs)
    participant M as MySQL

    B->>E: GET /api/v1/requests<br/>Authorization: Bearer AT
    rect rgba(120,120,120,0.12)
        Note over E: ① STATELESS — extract(headers, secret)<br/>I/O 없음, CPU 연산만
        E->>E: 서명 검증 (HMAC-SHA256 재계산·비교)
        E->>E: exp 검사 (만료?)
        E->>E: kind == Access 검사 (RT 오용 차단)
    end
    rect rgba(120,120,120,0.12)
        Note over E,R: ② STATEFUL — is_access_denied(jti, uid, iat)<br/>파이프라인 1왕복
        E->>R: EXISTS deny:jti:{jti}<br/>GET deny:user:{uid}
        R-->>E: (false, watermark 없음)
    end
    E->>H: AuthUser { user_id, dong, line_no, ... }
    H->>M: SELECT ... JOIN users u<br/>WHERE u.dong = ? AND u.line_no = ?
    M-->>H: rows (이웃 격리 강제)
    H-->>B: 200 [ ... ]
```

> **순서가 설계다** — stateless 검사가 먼저라서 위조·만료 토큰은 Redis에 닿기 전에 걸러진다.
> 무효 토큰 폭주가 Redis 부하로 번지지 않는다.

---

## Case 3 · Access 만료 → Silent Refresh (rotation) → 재시도

15분마다 자연스럽게 일어나는 흐름. 유저는 아무것도 느끼지 못한다. rotation의 핵심은 **Lua CAS 안에서 검증과 교체가 원자적**이라는 것.

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser<br/>(apiFetch)
    participant E as axum<br/>(extractor.rs)
    participant A as axum<br/>(auth.rs refresh)
    participant R as Redis<br/>(SessionStore)

    B->>E: GET /api/v1/requests<br/>Bearer AT (만료됨)
    E->>E: exp 검사 실패 (stateless — Redis 안 감)
    E-->>B: 401 Unauthorized

    Note over B: apiFetch가 401 감지<br/>동시 요청 여럿이어도 refresh는<br/>in-flight Promise 공유 — 1회만

    B->>A: POST /api/v1/auth/refresh<br/>Cookie: refresh=RT₁ (브라우저 자동 첨부)
    A->>A: RT₁ 서명·exp·kind==Refresh 검증
    rect rgba(120,120,120,0.12)
        Note over A,R: rotate() — Lua CAS 원자 실행
        A->>R: EVAL: sess:{sid} 존재? &&<br/>cur_refresh_jti == RT₁.jti ?
        Note over R: 일치 → cur_refresh_jti := RT₂.jti<br/>cur_access_jti := AT₂.jti<br/>rotations += 1, EXPIRE 30d 갱신 (rolling)
        R-->>A: "ok"
    end
    A-->>B: 200 { access_token: AT₂ }<br/>Set-Cookie: refresh=RT₂ (교체)
    Note over B: RT₁은 이 순간 죽었다 (1회용)

    B->>E: GET /api/v1/requests<br/>Bearer AT₂ (자동 재시도 1회)
    E-->>B: 200 [ ... ]
```

> **read-then-write로 짜면 안 되는 이유** — HGET으로 읽고 Rust에서 비교 후 HSET하면,
> 동시 refresh 두 개가 둘 다 옛 jti를 읽고 둘 다 통과한다(TOCTOU). Lua는 Redis 단일 스레드에서
> 원자 실행되므로 반드시 한쪽만 이긴다.

---

## Case 4 · 새로고침 — RequireAuth 부트스트랩

AT는 메모리 전용이므로 새로고침하면 사라진다. **이건 버그가 아니라 설계**다 — 복원은 쿠키 속 RT가 담당한다.

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser<br/>(RequireAuth)
    participant A as axum<br/>(auth.rs refresh)
    participant R as Redis<br/>(SessionStore)

    Note over B: 새로고침 — JS 메모리 초기화<br/>AT 소실, user만 persist에서 복원<br/>RT는 쿠키에 살아있음

    B->>B: RequireAuth 마운트<br/>→ 복원 중 스피너 표시
    B->>A: POST /api/v1/auth/refresh<br/>Cookie: refresh=RT (자동 첨부)

    alt 세션 살아있음
        A->>R: rotate(sid, RT.jti → RT′, AT′)
        R-->>A: "ok"
        A-->>B: 200 { access_token: AT′ } + Set-Cookie: RT′
        B->>B: AT′ 메모리 적재 → 자식 라우트 렌더
    else 세션 없음/만료 ("gone")
        A->>R: rotate(...)
        R-->>A: "gone"
        A-->>B: 401 + refresh 쿠키 제거 (Max-Age=0)
        B->>B: 로그인 페이지로 리다이렉트
    end
```

> **persist 함정 (M7 실전 Critical)** — persist 스키마에서 토큰을 빼도, 키 버전을 안 올리면
> 유저 브라우저에 **이미 저장된 옛 토큰이 rehydrate로 되살아난다.** `partialize`는 쓰기만 제어한다.
> 그래서 키가 `linenb-auth-v2`다.

---

## Case 5 · 탈취 시나리오 — 재사용 감지 → family 폐기 🚨

rotation이 존재하는 진짜 이유. 공격자가 RT₁을 복사해가면 **정상 유저와 공격자가 같은 토큰을 갖게 되고**, 둘 중 누가 먼저 쓰든 **두 번째 시도가 반드시 걸린다** (RFC 9700).

```mermaid
sequenceDiagram
    autonumber
    participant U as 정상 유저
    participant X as 공격자<br/>(RT₁ 복사함)
    participant A as axum<br/>(auth.rs refresh)
    participant R as Redis<br/>(SessionStore)

    Note over U,X: 둘 다 RT₁ 보유 — 서버는 아직 모른다

    U->>A: POST /auth/refresh (RT₁)
    A->>R: rotate: cur == RT₁.jti ?
    Note over R: 일치 → cur := RT₂.jti
    R-->>A: "ok"
    A-->>U: 200 AT₂ + Set-Cookie: RT₂
    Note over U: 정상 유저는 RT₂로 갈아탐

    X->>A: POST /auth/refresh (RT₁ ← 이미 소모된 토큰)
    A->>R: rotate: cur(RT₂.jti) == RT₁.jti ?
    R-->>A: "reused" 🚨 탈취 신호
    rect rgba(200,60,60,0.15)
        Note over A,R: family 전체 폐기
        A->>R: revoke(sid)<br/>→ sess:{sid} DEL, user_sess에서 SREM<br/>→ cur_access_jti 반환
        A->>R: deny_access(cur_access_jti, 잔여 TTL)
        Note over R: 살아있던 AT₂도 즉시 차단
    end
    A-->>X: 401 { error: "token_reuse_detected" }<br/>refresh 쿠키 제거 (Max-Age=0)

    Note over U: 다음 refresh 시 "gone" → 재로그인<br/>불편하지만 계정은 지켜졌다
```

> 순서가 반대여도 결과는 같다 — 공격자가 먼저 쓰면 정상 유저의 다음 refresh가 "reused"로 걸린다.
> rotation은 탈취를 **막지** 못하지만 **탐지하고 피해 창을 30일 → 최대 15분으로 줄인다.**

---

## Case 6 · 로그아웃 — 2계층 정리

"저장소에서 RT만 지우면 로그아웃"은 절반이다. **이미 발급된 AT가 15분 더 살아있기 때문**에, stateful 정리(세션 삭제)와 stateless 보정(denylist)이 세트다.

### 6-a. 개별 로그아웃 — `deny:jti`

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant A as axum<br/>(auth.rs logout)
    participant R as Redis<br/>(SessionStore)

    B->>A: POST /api/v1/auth/logout<br/>Cookie: refresh=RT
    A->>A: RT 검증 → sid 획득
    A->>R: revoke(sid)
    Note over R: sess:{sid} DEL (→ RT 재사용 원천 불가)<br/>user_sess:{uid}에서 SREM
    R-->>A: RevokedSession { cur_access_jti }
    A->>R: deny_access(cur_access_jti, 잔여수명)
    Note over R: deny:jti:{jti} = 1, TTL ≤ 15분<br/>AT가 어차피 죽을 시각 이후엔 자멸
    A-->>B: 204 + refresh 쿠키 제거 (Max-Age=0)
    Note over B: 메모리 AT 폐기, user store 초기화

    B--)A: (탈취자가 옛 AT로 요청해도)
    A--)R: is_access_denied → deny:jti HIT
    A--)B: 401 — 즉시 무효화 성립
```

### 6-b. 전체 로그아웃 — watermark로 O(1) 압축

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant A as axum<br/>(auth.rs logout-all)
    participant R as Redis<br/>(SessionStore)

    B->>A: POST /api/v1/auth/logout-all<br/>Bearer AT
    A->>R: revoke_all(user_id)
    Note over R: SMEMBERS user_sess:{uid} → sid 목록<br/>모든 sess:{sid} DEL + user_sess DEL
    Note over R: deny:user:{uid} = now + 1 (TTL ≤ 15분)<br/>jti N개 대신 타임스탬프 하나 — O(N) → O(1)
    R-->>A: OK
    A-->>B: 204

    Note over A: 이후 모든 요청의 extractor 검사:<br/>iat < watermark → 401<br/>+1인 이유: iat가 초 단위라 같은 초<br/>발급분(iat == now)까지 확실히 덮는다
```

---

## Case 7 · Redis 장애 — Fail-closed

stateful을 도입한 순간 생기는 새 질문: "저장소가 죽으면?" 답은 **닫혀서 실패**다. `From<RedisError> → ServiceUnavailable`이라 `?` 한 글자로 전파된다.

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant E as axum<br/>(extractor.rs)
    participant R as Redis 💀
    participant LB as LB / readyz

    B->>E: GET /api/v1/requests<br/>Bearer AT (유효한 토큰)
    E->>E: ① stateless 검증 통과
    E->>R: ② is_access_denied(...)
    R--xE: 연결 실패 (RedisError)
    Note over E: ? 연산자 → From⟨RedisError⟩<br/>→ AppError::ServiceUnavailable
    E-->>B: 503 Service Unavailable
    Note over B,E: 유효한 토큰인데도 거부 — 의도된 것.<br/>fail-open이면 "Redis 다운 = 모든 폐기 우회"가 되어<br/>Redis 공격이 곧 권한 상승 수단이 된다

    LB->>E: GET /readyz
    E->>R: PING
    R--xE: 실패
    E-->>LB: 503 → LB가 인스턴스 제외
    Note over LB: 인증 못 하는 인스턴스는<br/>트래픽을 받으면 안 된다
```

---

## 한눈에 — 케이스별 경로 요약

| Case | 트리거 | 경로 | Redis 연산 | 결과 |
|---|---|---|---|---|
| 1 로그인 | 사용자 | stateful | `create` (HSET+SADD) | AT(body) + RT(쿠키) |
| 2 일반 API | 매 요청 | stateless + 1왕복 | `EXISTS`+`GET` (pipeline) | 200 |
| 3 갱신 | AT 만료(15분) | stateful | `rotate` (Lua CAS) → "ok" | AT′+RT′, RT 1회용 소모 |
| 4 새로고침 | F5 | stateful | `rotate` → "ok"/"gone" | 복원 또는 재로그인 |
| 5 재사용 | 탈취된 RT | stateful | `rotate` → **"reused"** | family 폐기 + 401 🚨 |
| 6 로그아웃 | 사용자 | stateful + stateless 보정 | `revoke`+`deny_access` / `revoke_all`+watermark | 즉시 무효화 |
| 7 장애 | Redis 다운 | — | 에러 전파 | **503 fail-closed** |

핵심 비대칭 하나로 전체가 설명된다:

> **AT 검증은 초당 수백 회 → stateless에 최대한 가깝게 (Redis 1왕복이 전부).**
> **RT 검증은 15분에 1회 → 마음껏 stateful하게 (allowlist + CAS + 재사용 감지).**
> 비싼 통제를 드문 쪽에 몰아넣어, stateful의 통제력을 거의 공짜로 얻는다.
