# 라인이웃(옆집마켓) ─ M7 개발 로그 (Redis 토큰 수명주기)

작업 기간: 2026-07-17 ~ 진행 중
작업자: 단독 (Claude Code 협업 — Subagent-Driven Development)

이 문서는 PLAN2.md(설계·ADR)와 `docs/superpowers/plans/2026-07-16-redis-token-m7.md`(구현 계획)를
따라 진행한 M7의 실제 구현 흐름 기록이다. M1~M6은 `dev-log.md` 참조.

**진행 방식**: 태스크마다 새 구현 서브에이전트가 TDD로 구현·커밋하고, 독립 리뷰 서브에이전트가
스펙 준수 + 코드 품질을 검토한다. Critical/Important 지적은 수정 → 재리뷰 후 다음 태스크로
넘어가며, 승인 시점마다 GitHub(`zorba1029/lineup2`)에 push한다.

**마일스톤 ↔ 태스크 매핑**: M7-a=Task 1 / M7-b=Task 2·3 / M7-c=Task 4·5(전반) /
M7-d=Task 5(후반)·6·7 / M7-e=Task 8 / M7-f=Task 9 / M7-g=Task 10

---

## Task 1. Redis 인프라 배선 (M7-a) — `65ae465`

목표: 동작 변화 0으로 Redis를 배선만 한다. 게이트 = 기존 46개 테스트 전부 통과.

- `docker-compose.yml`에 `redis:7-alpine` (linenb-redis, 6379, redis-cli ping healthcheck).
  AOF 미사용 — 세션은 소멸 허용 데이터(재로그인 복구)라 영속화 불필요
- 의존성 추가: `redis 0.27`(tokio-comp + connection-manager) / `uuid 1` / `axum-extra 0.9`(cookie) / `time 0.3`
- `Config`에 `redis_url` / `cookie_secure` / `cookie_domain` + `.env.example` 반영
- `AppState`에 `redis: ConnectionManager` / `redis_prefix: Arc<String>`(운영 `""`) /
  cookie 설정 2종. `/readyz`가 DB → Redis 순으로 검사 (실패 시 503)
- `tests/common::test_app`이 `async fn`으로 — 테스트마다 `test:{uuid}:` 랜덤 prefix로
  Redis 키스페이스 격리 (병렬 테스트 오염 방지). 호출부 15곳 `.await` 일괄 수정

검증: 46/46 통과 · clippy clean · `redis-cli ping` → PONG.
리뷰: 승인 (이슈 0건). Minor 2건은 최종 리뷰 triage로 이월 — readyz의 ConnectionManager
clone 변수명(`conn`) 혼동 여지, 통합 테스트의 라이브 Redis 의존(기존 sqlx::test 관례와 동일).

사전 정리(컨트롤러): impl 시절의 정지된 `linenb-mysql` 컨테이너 제거(이름 충돌),
`.superpowers/`·`.omc/` gitignore, M6 산출물 문서 3건 별도 커밋(`1ed17c3`) —
에이전트의 `git add -A`에 잡파일이 휩쓸리지 않도록.

---

## Task 2. JWT 클레임 확장 — jti/sid/iat (M7-b 전반) — `8e3d07b` + 수정 `bb15642`

목표: `Claims`에 `jti`(토큰 고유 ID) / `sid`(세션=rotation family) / `iat`(발급 시각) 추가.
Redis 저장은 아직 없음 — 발급 헬퍼만 재구성.

- `Claims { user_id, dong, line_no, kind, jti, sid, iat, exp }` — access/refresh 동일 구조
- **jti/sid는 UUIDv7** (`Uuid::now_v7()`) — 사용자 결정(PLAN2 §7): ID에 발급 시각이 내장돼
  로그의 jti만으로 발급 시점 역추적 가능. Redis 키 용도라 정렬성 이득은 없고 보안은 중립
- `encode_token(state, row, kind, sid) -> (token, jti)` + `issue_token_pair -> TokenPair`
  — `iat`/`exp`를 같은 `now`에서 계산 (기존 `exp_in`의 독립 `Utc::now()` 호출 제거 효과)
- login/signup은 임시 throwaway sid, refresh는 `claims.sid` 유지 (Task 4~5에서 Redis 연결)
- TDD: `claims_carry_jti_sid_iat` RED(컴파일 에러) → GREEN

검증: 47/47 (신규 1) · clippy clean.
리뷰: Important 1건 — `#[allow(dead_code)]`를 `TokenPair` 구조체 전체에 걸어 사용 중인
필드의 죽은 코드 감지까지 꺼버림. **필드 단위로 축소**(`access_jti`/`refresh_jti`만)하는
수정 후 재리뷰 승인. 교훈: 임시 allow는 최소 범위로 — 구조체 레벨 allow는 미래의 회귀를 가린다.

---

## Task 3. SessionStore — Redis 세션 스토어 모듈 (M7-b 후반) — `376ae0b`

목표: Redis 키 4종의 유일한 접근 지점 `auth/session.rs`. Redis 명령을 모듈 밖으로 내보내지
않는다 (키 스키마 정합성 캡슐화 — SQL inline 관례와 다른 결정, PLAN2 §5.2).

- 키: `sess:{sid}` HASH / `user_sess:{uid}` SET / `deny:jti:{jti}` / `deny:user:{uid}` —
  전부 `redis_prefix` 헬퍼 경유
- `rotate()` = **Lua compare-and-swap**: EXISTS → cur_refresh_jti 비교 → HSET(jti 교체) +
  HINCRBY(rotations) + EXPIRE(rolling TTL)를 한 스크립트로 원자화.
  결과 `RotateOutcome::{Ok, Reused, Gone}` — 재사용 감지(Task 5)의 기반
- `revoke()`는 삭제된 세션의 `cur_access_jti` 반환(호출자가 denylist 등록), 멱등
- `revoke_all()` = 전 세션 삭제 + `deny:user` watermark / `is_access_denied()` =
  EXISTS + watermark 비교를 파이프라인 1 round-trip
- `list()`는 죽은 sid를 SET에서 lazy 정리, `last_used_at` 내림차순
- `error.rs`: `ServiceUnavailable`(503) + `From<redis::RedisError>` — **fail-closed** 원칙
- 전용 테스트 `tests/session_store.rs` 4종 (MySQL 불필요): rotation ok/reused/gone,
  revoke 멱등 + access_jti 반환, list/owner/revoke_all + watermark, denylist
- 편차: `sort_by` → `sort_by_key(Reverse(...))` (clippy 지적, 의미 동일)

검증: session_store 4/4 · 전체 51/51 · clippy clean.
리뷰(opus, 동시성 집중): **승인, Critical/Important 0건**. 핵심 확인 — rotate CAS는 검증·교체가
전부 Lua 안(단일 스레드 실행)이라 클라이언트 TOCTOU 없음, create는 MULTI/EXEC, 키 4종 전부
prefix 헬퍼 경유(우회 없음). Minor 4건은 최종 리뷰 triage로 이월: ① revoke_all의 TTL u64 캐스트에
`.max(1)` 가드 부재(deny_access와 비대칭) ② revoke 멱등성은 순차 한정(동시 호출 시 둘 다 Some —
결과는 무해) ③ list lazy 정리의 안전성이 "sid는 UUID" 호출자 관례에 의존 ④ `parse().unwrap_or(0)`이
손상 데이터를 조용히 0으로 강제(plan-mandated).

---

## Task 4. httpOnly 쿠키 발급 + login/signup 세션 생성 (M7-c 전반) — `f5fb9bb` + 수정 `fef2b6a`

목표: refresh 토큰을 body에서 httpOnly 쿠키로 옮기고(ADR-2), 로그인/가입 시 Redis 세션을 실제로
생성한다. 이 시점부터 서버가 "어떤 기기가 로그인 중인지" 안다.

- `auth/cookie.rs` 신설 — `build_refresh_cookie`: `HttpOnly + SameSite=Lax + Path=/api/v1/auth +
  Max-Age=refresh TTL`, `Secure`/`Domain`은 설정 조건부. 속성 회귀 방지 unit 테스트 3종
- `AuthResponse`에서 `refreshToken` 제거 — body는 `{ user, accessToken }`만
- `start_session` 공용 헬퍼: sid(UUIDv7) 생성 → `issue_token_pair` → `SessionStore::create`
  (device = User-Agent 200자 절단) → CookieJar에 refresh 쿠키 장착. signup/login이 공유.
  Redis 실패 시 `?` 전파로 쿠키·토큰이 응답으로 새지 않음 (리뷰어 확인)
- Task 2의 `TokenPair` 필드 `#[allow(dead_code)]` 2줄 제거 — 필드가 실제 소비되기 시작
- 테스트 헬퍼 확장: `call_full`(헤더 반환 + Cookie 전송) / `set_cookie_value` / `signup_with_cookie`

검증: 55/55 → 수정 후 동일 (35 unit + 6 auth + 7 offers + 3 requests + 4 session_store) · clippy clean.
리뷰: Important 2건 → 수정 후 재리뷰 승인. ① `clear_refresh_cookie`가 `max_age(0)`과
`make_removal()` 두 만료 메커니즘을 중첩 → make_removal 단일화 ② 통합 테스트가 쿠키 존재만
확인 → Set-Cookie 와이어 헤더의 HttpOnly/SameSite/Path/Max-Age 단언 추가. 교훈: 빌더 unit
테스트만으로는 부족 — 보안 속성은 실제 HTTP 응답 파이프라인을 통과한 값을 단언해야 한다.

---

## Task 5. refresh rotation + 재사용 감지 (M7-c 후반 + M7-d 전반) — `f522772`

목표: refresh를 1회용으로 (rotation). 이미 회전된 옛 토큰이 오면 탈취 신호로 보고 세션
계열(family) 전체를 폐기한다 — RFC 9700의 재사용 감지 패턴.

- `POST /auth/refresh` 전면 교체: 쿠키 입력 → 서명/kind 검증 → `SessionStore::rotate`(Lua CAS)
  → Ok면 새 access(body) + 새 refresh(Set-Cookie), `RefreshBody` DTO 삭제
- **Reused** → `revoke(sid)` + 그 세션의 `cur_access_jti`를 denylist 등록(TTL=access TTL) +
  `tracing::warn`(user_id/sid만 — 토큰 값 로그 금지) + 401 `token_reuse_detected`
- 에러 경로 쿠키 처리를 위해 outer `refresh() -> Response` + `refresh_inner() -> Result` 구조:
  401 계열(Unauthorized/ReuseDetected)에만 removal 쿠키, 503(Redis 다운)은 쿠키 보존
- 테스트 3종 (`tests/token_flow.rs`): rotation 성공(쿠키 회전 + 새 access로 /me), 재사용 →
  **최신 쿠키까지 거부**(family 전멸 증명), 쿠키 없음 401
- 여담: 첫 구현 에이전트가 API 세션 만료로 중단 → 미커밋 작업(error variant + 테스트 파일)을
  두 번째 에이전트가 검수·승계해 완성. SDD 원장 덕에 유실 없이 재개

검증: 58/58 (55 + token_flow 3) · clippy clean.
리뷰(opus, 보안 집중): **승인, Critical/Important 0건**. 핵심 확인 — 토큰을 CAS 전에 발급하지만
실패 분기에서 pair가 drop되어 응답/로그 어디에도 새지 않음, Reused 200 응답 경로 없음,
revoke의 동시 호출 None 처리 무패닉. Minor 2건 이월: ① 유효 서명 + 삭제된 유저의 refresh가
404로 떨어지며 removal 쿠키 미발급 (브리프의 실패 계약 밖 엣지) ② session.rs의
`unwrap_or(0)` — Task 3 리뷰와 중복 지적.

---

## Task 6. extractor denylist/watermark 검사 (M7-d 중반) — `99a4da2`

목표: 모든 보호 API의 진입점인 `AuthUser` extractor가 폐기된 access 토큰을 차단하게 한다.
이 12줄로 로그아웃/강제 종료된 토큰이 남은 수명(≤15분) 동안에도 무력화된다.

- `AuthUser`에 `jti / sid / iat` 추가 (검증된 claims에서 채움 — 헤더 재파싱 아님)
- `from_request_parts`: `extract()` 성공 **후에만** `is_access_denied(jti, user_id, iat)` 1회
  — 쓰레기 토큰은 Redis 왕복 없이 서명 단계에서 걸러짐 (순서 중요)
- 순수 함수 `extract()`는 Redis를 모름 — 단위 테스트 7종이 Redis 없이 그대로 유지
- Redis 오류는 `?` 전파로 503 (fail-closed, Task 3의 From<RedisError> 재사용)

검증: 58/58 · clippy clean · 신규 테스트 없음(계획대로 — denylist 통합 검증은 Task 7 소유).
리뷰: 승인, 이슈 0건. 리뷰어가 diff 절단으로 확인 못 한 "테스트 단언 무변경"은 컨트롤러가
직접 확인 (변경된 assert 0건). 아키텍처 그대로: 순수부/상태부 분리 유지.

---

## Task 7. logout 서버 무효화 (M7-d 후반) — `7681250`

목표: M7의 출발점이었던 문제를 해소 — "로그아웃해도 서버는 204만 돌려주고 refresh 토큰은
30일간 유효"(§0 한계 1)를 실제 서버측 무효화로 교체.

- `POST /auth/logout` 교체: 쿠키의 refresh로 세션 식별 → `revoke(sid)` + 반환된
  `cur_access_jti`를 denylist 등록(TTL=access TTL) → removal 쿠키. **항상 204 (멱등)**
- 인증 강제 없음 — access가 만료된 상태에서도 로그아웃 가능해야 하므로 `AuthUser` 미사용
- 에러 비대칭이 핵심: JWT decode 오류는 조용히 삼킴(로그아웃은 관용적), Redis 오류는
  `?`로 503 전파(fail-closed 유지). removal 쿠키는 모든 분기 밖에서 무조건 장착
- 테스트 1종 추가: 204+removal(`refresh_token=`) → 그 쿠키로 refresh 401 → **폐기된
  access로 /me 401** — Task 6 extractor denylist의 첫 통합 검증

검증: 59/59 (token_flow 4) · clippy clean · RED→GREEN.
리뷰: 승인, 이슈 0건. Minor 2건 이월: ① denylist TTL이 잔여 수명이 아닌 전체 access TTL
(보수적 — 보안 문제 아님, 브리프 명시값) ② kind!=Refresh 분기 테스트 미커버 (가드는 존재).

---

## Task 8. 세션 API — 목록/개별 해지/전체 로그아웃 (M7-e) — `ceeac56`

목표: 멀티 디바이스 세션 관리의 백엔드 API 3종 (ADR-3에 따라 FE 화면은 만들지 않음).

- `GET /auth/sessions` — `{ sessions: [{sid, device, createdAt, lastUsedAt, current}] }`.
  `current`는 검증된 JWT 클레임(`auth.sid`) 비교 — 클라이언트 값 아님
- `DELETE /auth/sessions/:sid` — `match owner_of(sid) { Some(uid) if uid == auth.user_id }`
  한 arm에서 소유 확인과 분기가 원자적. 타인/없는 sid는 동일하게 404 (존재 은닉).
  삭제 세션의 `cur_access_jti` 즉시 denylist
- `POST /auth/logout-all` — `revoke_all` + removal 쿠키. **watermark를 `now+1`로 저장**
  (같은 초에 발급된 access 확실 차단 — PLAN2 §7 확정 사항, 부작용 주석 포함)
- 테스트 2종: 두 기기 시나리오에서 개별 해지(per-session denylist)와 전체 로그아웃
  (user watermark)을 **분리 검증 후 결합** / 타인 세션 삭제 404

검증: 61/61 (token_flow 6) · clippy clean · 기존 session_store 테스트 무수정 green.
리뷰: 승인. 리뷰어가 diff 밖이라 확인 못 한 "lastUsedAt 내림차순"은 컨트롤러가 확인
(session.rs:164의 `sort_by_key(Reverse)` — Task 3 구현분). Minor 1건 이월: delete_session의
owner_of→revoke 사이 동시 revoke 시 deny_access가 조용히 생략되는 좁은 race (무해하나
단일 삭제 경로의 의도와 미세 불일치).

---

## Task 9. FE 쿠키 전환 — 메모리 access + silent refresh (M7-f) — `d7294dc` + 수정 `96fb1dc`

목표: FE에서 refresh 토큰의 존재 자체를 지운다. access는 메모리에만, 세션 복원은 httpOnly
쿠키를 통한 silent refresh로.

- `AuthSession`에서 refreshToken 제거, `grep refreshToken src/` → 0건
- Zustand persist `partialize`가 `user`만 저장 — accessToken은 메모리 전용
- `api.ts`: `credentials: 'include'`, `refreshAccessToken()` 쿠키 기반 재작성 + export
  (in-flight 공유·401 1회 재시도 구조는 유지)
- `RequireAuth`: 새로고침 시 accessToken이 없으면 silent refresh 1회 → 성공 시 복원 /
  실패 시 /login. 복원 중 스피너, effect cleanup(alive 플래그)
- BE: CORS `allow_credentials(true)` 한 줄
- 검증: typecheck/build clean(152 modules), clippy clean. 브라우저 라운드트립은 Task 10 후
  스택 기동 시 수행 예정

리뷰: **Critical 1건** — 기존 사용자의 localStorage v1 키(`linenb-auth`)에 남은 옛
accessToken이 Zustand 기본 merge로 **rehydrate되어 메모리에 부활**, silent refresh
부트스트랩을 우회하고 "토큰은 localStorage에 없다"는 핵심 보안 속성을 기존 사용자에게
깨뜨림 (partialize는 쓰기만 제어 — 읽기는 못 막는다). 수정: 키를 `linenb-auth-v2`로 승격
(rehydrate 소스에서 토큰 원천 제거) + 모듈 로드 시 v1 키 무조건 삭제(토큰 평문 잔존 제거)
— 두 겹의 독립 방어. 재리뷰 승인. restoring 초기화 레이스도 이 수정으로 무효화.
교훈: **persist 스키마를 좁힐 때는 반드시 키 버전을 올려라** — partialize 변경만으로는
기존 저장분이 그대로 되살아난다.

---

## Task 10. fail-closed 검증 + 문서 마감 (M7-g) — `fc56c37`

목표: Redis 장애 시 인증 계층이 열리는 게 아니라 닫히는 것(fail-closed)을 자동 테스트로
증명하고, M7 산출물을 문서에 반영한다.

- fail-closed 테스트: 살아있는 앱에서 유효 access 확보 → 닫힌 포트를 가리키는
  ConnectionManager(재시도 1, 타임아웃 200ms — CI 행 방지)로 앱 재구성 → `GET /auth/me`
  → **503 + `service_unavailable`** 이중 단언. 실측은 dead-manager 경로로 통과
- README: 스택 `MySQL 8 · Redis 7`, 빠른 시작 `up -d mysql redis`, env 표
  +REDIS_URL/+COOKIE_SECURE, 테스트 수 62(단위 35 + 통합 27) 실측 반영, M7 마일스톤 추가
- `access-refresh-token.md` §9 추가 (§1~8은 M6 시점 기준임을 명시) / `dev-log.md`에
  M7 로그 참조 한 줄
- 여담: 이 태스크도 첫 에이전트가 연결 오류로 중단 → 두 번째가 미커밋분 검수 후 완성
  (M7에서 두 번째 승계 — 원장 + 미커밋 diff 덕에 재작업 없음)
- 계획 변경(컨트롤러): 원래 이 태스크에 있던 main 머지를 회수 — 브랜치 전체 최종 리뷰
  통과 후 머지하도록 순서 조정 (머지 후 리뷰는 게이트가 아니므로)

검증: 62/62 · clippy clean · typecheck/build clean (gzip ~105KB).
리뷰: 승인, 이슈 0건 (장식용 `---` 중복 1건은 이 항목 삽입으로 해소).

---

## 최종 whole-branch 리뷰 & 실기동 검증 — 수정 `212ca2e`

10개 태스크 완료 후 브랜치 전체(24 커밋)를 최상위 모델로 최종 리뷰. 태스크별 게이트가
볼 수 없는 교차 관심사(보안 불변식의 전 구간 유지, 키/TTL 정합, 에러 계약 일관성)와
이월된 Minor 14건의 triage가 목적.

**결과: "With fixes" — Critical 0, Important 2 (둘 다 수정 완료):**
1. 유효 서명 + 삭제된 유저의 refresh → 404 + 쿠키 잔존 (스펙 §3.4는 401) →
   `fetch_by_id`의 NotFound를 Unauthorized로 매핑 (removal 쿠키 경로 합류) + 커버 테스트
2. `revoke()`의 `unwrap_or(0)` — 손상 해시의 user_id 파싱 실패 시 `user_sess:0`에
   **잘못된 키 SREM 쓰기** → 파싱 실패 시 해시만 삭제하고 `Ok(None)` + 커버 테스트

이월 Minor 14건 중 12건 accept-as-is (사유와 함께 PLAN2 §7에 기록). 교차 확인 통과:
전 보호 라우트가 AuthUser 경유(denylist 우회 없음), 토큰 값 로그/응답 유출 없음,
CORS credentials + 구체 origin 조합 유효, 쿠키 Path와 FE API_BASE 정합.

**실기동 검증 (OrbStack 스택 + Chrome):**
- 와이어(curl): login body `{user, accessToken}`만 + Set-Cookie
  `HttpOnly; SameSite=Lax; Path=/api/v1/auth; Max-Age=2592000` / rotation 후 옛 쿠키
  → 401 `token_reuse_detected` / family 전멸(최신 쿠키도 401) / logout 204 + removal
- 브라우저: 로그인 → `linenb-auth-v2`에 **user만**(v1 키 삭제 확인) → 새로고침 →
  **silent refresh로 세션 복원** (Network: `POST /auth/refresh` 200 → `/me` 200) →
  로그아웃 → /login 복귀. 메모리 토큰이 리로드로 소멸했는데 로그인이 유지된 것
  자체가 httpOnly 쿠키 경로의 증명

최종: **64/64** (단위 35 + 통합 29) · clippy clean.

---

## 마무리 — M7 총평

### 최종 테스트 수 (Task 10 기준 실측)

| suite | 수 |
|---|---|
| 단위 (`cargo test --lib`) | 35 |
| auth_flow | 6 |
| offers_flow | 7 |
| requests_flow | 3 |
| session_store | 5 |
| token_flow | 8 |
| **통합 소계** | **29** |
| **전체** | **64** (최종 리뷰 수정분 +2 반영) |

### 배운 점

1. **Lua CAS 원자화** — `rotate()`의 검증·교체를 Lua 스크립트 한 블록에 넣어야 TOCTOU가 없다. 클라이언트측 READ-then-WRITE는 경쟁 구간이 생긴다. `SessionStore`가 Redis 명령을 모듈 밖으로 내보내지 않는 캡슐화가 이 원칙을 강제한다 (Task 3).
2. **watermark `now+1` 처리** — `logout-all`이 watermark를 저장할 때 `iat ≤ watermark`를 사용하면 같은 초에 발급된 access 토큰이 통과한다. `now+1`로 저장해 동시각 발급 토큰까지 확실히 차단. 부작용(1초 미래 access도 막힐 수 있음)은 실용상 무해 (Task 8, PLAN2 §7 확정).
3. **persist 스키마를 좁힐 때 반드시 키 버전을 올려라** — `partialize`는 쓰기만 제어하고, 기존 localStorage 저장분은 그대로 rehydrate된다. `linenb-auth` → `linenb-auth-v2` 승격 + 구버전 키 즉시 삭제로 두 겹 방어 (Task 9 Critical 수정).
4. **보안 속성은 실제 HTTP 파이프라인을 통과한 값으로 단언하라** — 쿠키 빌더 unit 테스트만으로는 `HttpOnly / SameSite / Path / Max-Age`가 실제 응답 헤더에 실렸는지 검증이 안 된다. 통합 테스트에서 `Set-Cookie` 와이어 헤더를 파싱해 단언해야 한다 (Task 4 Important 수정).
5. **임시 `#[allow(dead_code)]`는 최소 범위로** — 구조체 레벨 allow는 내부 필드의 미래 회귀까지 가린다. 필드 단위로 걸어야 구조체 다른 필드의 경고가 살아남는다 (Task 2 Important 수정).

### PLAN2 §7 후속 항목 포인터

PLAN2 §7의 "미결정" 항목 중 `watermark 초 단위 이슈`는 Task 8에서 `now+1`로 확정되어 구현에 반영됐다. 잔여 이월 항목(revoke_all TTL max(1) 가드 부재, list lazy 정리 UUID 관례 의존, `parse().unwrap_or(0)` 손상 데이터 묵음 처리)은 PLAN2 §7에 minor 항목으로 남아 있으며, AWS 배포 phase 이후 필요 시 처리한다.
