# 로그인 → access token 발급·검증·갱신 Q&A — 클라이언트와 서버를 잇는 전체 사이클

**대상 독자**: `routes/auth.rs`의 `login` 핸들러부터 프론트엔드 `apiFetch`까지, access 토큰이
어디서 발급되고 어디서 검증되는지 한 줄로 꿰고 싶은 개발자.
**예제 코드베이스**: 라인이웃 lineup2 (M7 인증 구현). 상세 file:line 맵은
`access-refresh-token2.md`, 원리 설명은 `docs/jwt-token-guide.md` 참조.

| 버전 | 날짜 | 변경 |
|---|---|---|
| 0.1 | 2026-07-28 | 세션 Q&A 정리 (login 핸들러 ↔ 클라이언트 연결 흐름) |

---

## Q. `login` 함수에서 access token을 받아 검증하는 부분을 이해하고 싶다. 클라이언트 코드와도 연결해서.

먼저 개념 하나부터 정리하면 이해가 쉬워진다:

> **`login` 함수는 access token을 "검증"하는 곳이 아니라 "발급"하는 곳이다.**
> 검증은 이후의 모든 보호된 API 요청에서 `auth/extractor.rs`의 `AuthUser`가 담당한다.

전체 사이클을 클라이언트 ↔ 서버로 연결해 따라가면 다섯 단계다.

---

## ① 클라이언트: 로그인 요청

`frontend/src/features/auth/useLogin.ts:19-24` — 로그인 폼이 제출되면 TanStack Query
mutation이 `apiFetch('/auth/login', { skipAuth: true })`를 호출한다.

`skipAuth: true`인 이유: 아직 토큰이 없으니 `Authorization` 헤더를 붙이지 않기 위해서다
(`frontend/src/lib/api.ts:33-38`의 `buildHeaders`가 이 플래그를 본다).

## ② 서버: 비밀번호 검증 → 토큰 발급

`login` 핸들러 (`backend/src/routes/auth.rs:115-138`)는 세 단계다:

1. username으로 유저 조회 → 없으면 401
2. `password::verify` — argon2로 해시 대조 → 틀리면 401
   ("유저 없음"과 "비번 틀림"을 구분하지 않는 것은 계정 존재 노출 방지)
3. **`start_session`** (auth.rs:314-329) — 발급의 핵심:
   - `sid`(세션 ID, UUIDv7) 생성
   - `issue_token_pair` (auth.rs:376-380) → **access + refresh 두 개의 JWT**를 서명.
     클레임은 `{ user_id, dong, line_no, kind, jti, sid, iat, exp }` (auth.rs:361-370)
   - Redis에 세션 등록 (`sessions().create`) — 이후 rotation/무효화의 근거
   - 응답을 **두 채널로 분리**:
     refresh → httpOnly 쿠키 (JS 접근 불가) / access → JSON body의 `accessToken`

## ③ 클라이언트: 토큰 저장

`useLogin.ts:26-30`의 `onSuccess` → `setSession(data)`.

`frontend/src/lib/auth.ts:21-35`를 보면 **access 토큰은 Zustand 메모리에만** 남고,
localStorage(`linenb-auth-v2`)에는 `partialize`로 user만 저장된다. refresh 쿠키는 브라우저가
알아서 보관한다 — **JS 코드 어디에도 refresh를 만지는 곳이 없다** (M7 ADR).

## ④ 이후 요청: 여기가 "검증"

이후 모든 API 호출에서:

**클라이언트** — `api.ts:34-37`이 메모리의 access를 꺼내
`Authorization: Bearer <token>` 헤더로 부착한다.

**서버** — 핸들러 시그니처에 `auth: AuthUser`가 있으면 (예: `me` — auth.rs:226-228)
axum이 자동으로 `backend/src/auth/extractor.rs:49-56`의 `from_request_parts`를 실행한다.
검증은 2단계:

1. **순수 검증** `extract()` (extractor.rs:25-43):
   `Bearer ` 접두사 확인 → JWT 서명·만료 검사 (`auth/jwt.rs:30-35`) →
   `kind == Access` 확인 (refresh 토큰을 access 자리에 넣는 것 차단). 실패는 전부 401.
   이 함수는 Redis를 모르므로 단위 테스트가 격리된다.
2. **상태 검증** (Redis): `is_access_denied` — 개별 폐기(`deny:jti`)나 전체 무효화
   watermark(`deny:user`)에 걸리면 **서명이 유효해도 401**. Redis가 죽으면 통과가 아니라
   503 (fail-closed).

## ⑤ 만료 시: 자동 갱신

access TTL(15분)이 지나 401이 오면 `api.ts:123-130`이 개입한다:

- `refreshAccessToken()`이 쿠키만으로 `POST /auth/refresh` 호출
- 서버가 rotation(refresh 1회용 교체, Lua CAS) 후 새 access를 주면 메모리에 갱신
- **원래 요청을 1회 재시도** (`_isRetry` 가드로 무한루프 방지)
- 동시에 여러 요청이 401을 맞아도 `api.ts:71-74`의 in-flight promise 공유로 refresh는
  한 번만 나간다

새로고침 시엔 메모리가 비므로 `frontend/src/components/auth/RequireAuth.tsx:17-26`이 같은
함수로 silent refresh 해서 로그인 상태를 복원한다 (복원 중 스피너 → 실패 시 /login 리다이렉트).

---

## 전체 흐름 한 장

```
[로그인]   useLogin ──POST /auth/login──▶ login → start_session
                                          ├─ body: accessToken ──▶ Zustand 메모리
                                          └─ Set-Cookie: refresh ─▶ 브라우저 (httpOnly)

[매 요청]  apiFetch ──Bearer access──▶ AuthUser extractor
                                       ├─ JWT 서명·만료·kind 검사 (extract)
                                       └─ Redis denylist/watermark 검사 → 핸들러 실행

[만료]     401 → refreshAccessToken (쿠키) → rotation → 새 access → 재시도

[새로고침] RequireAuth → silent refresh (쿠키) → 새 access → 화면 복원
```

요약: **발급은 `start_session`, 부착은 `buildHeaders`, 검증은 `AuthUser` extractor,
갱신은 `apiFetch`의 401 처리** — 이 네 지점이 access 토큰 수명주기의 전부다.

---

## 관련 파일 맵

| 역할 | 파일 |
|---|---|
| 로그인/refresh 핸들러, 토큰 발급 | `backend/src/routes/auth.rs` |
| JWT encode/decode, Claims | `backend/src/auth/jwt.rs` |
| Bearer 검증 extractor (2단계) | `backend/src/auth/extractor.rs` |
| Redis 세션 스토어 (rotation CAS/denylist) | `backend/src/auth/session.rs` |
| refresh 쿠키 빌더 | `backend/src/auth/cookie.rs` |
| API 클라이언트 (Bearer 부착, 401→refresh→재시도) | `frontend/src/lib/api.ts` |
| 인증 스토어 (access 메모리 전용) | `frontend/src/lib/auth.ts` |
| 로그인 mutation | `frontend/src/features/auth/useLogin.ts` |
| 보호 라우트 + silent refresh | `frontend/src/components/auth/RequireAuth.tsx` |
