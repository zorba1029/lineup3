# CLAUDE.md ─ 라인이웃(옆집마켓) impl3 : Kubernetes 실습 컨텍스트

이 파일은 **Claude Code가 세션 시작 시 자동으로 읽는** 프로젝트 안내서다.

## 1. 프로젝트 한 줄 / 이 repo의 정체

같은 아파트 동·라인(예: 01라인 = 101·201·301·401·501호) 이웃 간 즉시 물품 대여 매칭 모바일 웹.
앱 기능은 **M7까지 완성**(Redis 기반 토큰 수명주기 — httpOnly refresh 쿠키, rotation + 재사용 감지, 즉시 무효화).

이 repo(`zorba1029/lineup3`, private)는 **Jenkins CI/CD를 완주한 `zorba1029/lineup2`(= `../impl2`)에서
fork**한 후속 저장소다. **`../impl2`는 수정 금지** (Jenkins CI/CD 완성본 = 참조 전용).

> **impl3의 목적: 로컬 개발부터 CI/CD·배포까지 전 과정을 Kubernetes로 재구성하는 실습.**
> 앱 소스(backend/frontend)는 그대로 두고, **배포·운영 방식만** k8s로 옮긴다.
> 로컬 맥북 + **OrbStack 내장 Kubernetes**로 전부 진행한다.

계보: `lineup`(M6 동결, `../impl`) → `lineup2`(M7 + Jenkins CI/CD, `../impl2`) → **`lineup3`(k8s, 여기)**

## 2. 필수 참조 문서

**k8s 실습 (이번 단계)**
1. **`./k8s/README.md`** ─ k8s 실습 로드맵·진행 로그 (착수 시 생성). 진행 상황의 진실.
2. **`../impl2/cicd/README.md`** ─ 직전 단계(Jenkins CI/CD) 완주 기록 10 Phase. k8s로 옮길 때
   "무엇을 왜 했는지" 대조용. `../impl2/docs/jenkins-setup.docx`는 그 종합 문서.

**앱 도메인·인증 (그대로 유효)**
3. **`./PLAN2.md`** ─ M7 인증 설계 & ADR (현재 아키텍처의 진실).
4. **`./PLAN.md`** ─ M1~M6 종합 플랜 (도메인 엔티티, MySQL DDL, REST API, 화면 12개).
5. **`./access-refresh-token2.md`** ─ M7 인증 구현 위치 참조 (file:line, 수명주기, 에러 계약, 테스트 맵).
6. **`./dev-m7-log.md`** / `dev-log.md` ─ 구현·리뷰 기록.

## 3. 기술 스택

| Layer | 의존성 |
|---|---|
| Frontend | React 18, TypeScript, Vite, Tailwind 3, React Router 6, TanStack Query 5, Zustand 4, react-hook-form, zod |
| Backend  | Rust, axum 0.7, sqlx 0.8 (mysql), redis 0.27 (ConnectionManager), jsonwebtoken 9, argon2 0.5, uuid (v7), axum-extra (cookie), tokio, tower-http, validator, dotenvy, tracing |
| Store    | MySQL 8 (도메인) · Redis 7 (세션/denylist — AOF 없음, 소멸 허용) |
| 빌드     | pnpm (FE), cargo (BE) · 멀티스테이지 Dockerfile (backend: rust→debian-slim / frontend: node→nginx) |
| **플랫폼** | **Kubernetes (OrbStack 내장), kubectl, 매니페스트(YAML)** — 실습하며 확정 |

## 4. 디렉토리

```
impl3/
├── CLAUDE.md / PLAN.md / PLAN2.md / README.md
├── dev-log.md / dev-m7-log.md / access-refresh-token{,2}.md
├── k8s/                        # ⬅ 이번 단계 산출물 (매니페스트 + 로드맵). 착수 시 생성
├── docker-compose.yml          # mysql + redis + adminer (로컬 인프라 — k8s 전환 대상)
├── backend/                    # Rust axum + Dockerfile + .dockerignore
│   ├── migrations/0001_init.sql
│   ├── tests/                  # #[sqlx::test] 통합 (라이브 MySQL root + Redis 필요)
│   └── src/{lib,main,config,db,error}.rs
│       ├── auth/{password,jwt,extractor,session,cookie}.rs
│       ├── models/ · routes/ · tasks/expire.rs · util/
├── frontend/                   # React/Vite + Dockerfile(nginx) + nginx.conf
│   └── src/{components,routes,features,lib}/
├── cicd/                       # 📌 impl2에서 딸려온 Jenkins 실습 기록 (참조 전용, k8s와 무관)
├── infra/ · aws-deploy/        # 📌 AWS Terraform 산출물 (참조 전용)
└── docs/                       # JWT 가이드 · Jenkins 정리 문서 등
```

> `cicd/`·`infra/`·`aws-deploy/`는 **이전 단계의 참조 자료**다. k8s 신규 작업은 전부 `k8s/`에서 한다.

## 5. 자주 쓰는 명령어

```bash
# ── 로컬 개발 (k8s 없이, 기존 방식) ─────────────────────────
cp .env.example .env && cp .env.example backend/.env
docker compose up -d mysql redis          # 3306 + 6379
cd backend && cargo run                   # http://localhost:8080
cd frontend && pnpm dev                   # http://localhost:5173

# 테스트 (통합은 MySQL root + 라이브 Redis 필요)
cargo test --lib                                                  # 단위 35
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test    # 전체 64
cargo clippy --all-targets -- -D warnings                         # 커밋 게이트

# ── Kubernetes (OrbStack 내장) ──────────────────────────────
# OrbStack 설정에서 Kubernetes 토글 ON 후:
kubectl config current-context            # → orbstack
kubectl get nodes
kubectl get pods -A
# (k8s/ 매니페스트 적용 명령은 실습 진행하며 이 절에 추가한다)
```

## 6. 진행 방식 (실습 학습 — 중요)

이 repo의 k8s 작업은 **사용자가 직접 손으로 익히는 실습**이다. impl2의 Jenkins 실습과 동일한 방식:

- **Claude가 자동으로 다 처리하지 않는다.** 단계별로 하나씩, 사용자가 명령을 직접 실행하고
  결과를 보고하면 다음 단계를 안내한다.
- **매니페스트·설정 파일도 사용자가 직접 작성한다.** Claude는 "무엇을 왜 쓰는지"와 각 줄의 의미를
  설명하고, 파일 생성은 사용자가. (노트·기록 문서는 Claude가 작성 가능)
- 각 명령·개념은 **"왜 이렇게 하는가"** 를 표·다이어그램으로 곁들여 설명한다.
- **실패도 학습 기회**로 삼는다 (impl2에서 `.dockerignore` 누락, pnpm 버전 충돌 등을 직접 겪으며 배움).
- 진행 기록은 `k8s/`에 Phase별 노트로 남긴다 (impl2의 `cicd/` 구조를 따름).

## 7. 핵심 컨벤션 (앱 — 그대로 유효)

### 7.1 백엔드
- 모든 핸들러는 `Result<Json<T>, AppError>` 반환. 에러 변환은 `?` 로 통일.
- DB(SQL) 접근은 `routes/*.rs`에 inline. **단 Redis는 정반대 — 모든 Redis 명령은
  `auth/session.rs`(SessionStore) 안에만 존재.** routes에서 Redis 직접 호출 금지.
- 트랜잭션(특히 `POST /offers/:id/accept`): `BEGIN; SELECT ... FOR UPDATE`.
- **권한 격리는 모든 쿼리에 강제**: `JOIN users u ... WHERE u.dong = ? AND u.line_no = ?`
- JWT 클레임 `{ user_id, dong, line_no, kind, jti, sid, iat, exp }` — jti/sid는 UUIDv7.

### 7.2 인증 컨벤션 (PLAN2 ADR — 위반 금지)
- **refresh 토큰은 body/localStorage에 절대 노출 금지.** httpOnly 쿠키로만.
- **refresh는 1회용(rotation).** 검증→교체는 SessionStore Lua CAS 안에서만 (TOCTOU 방지).
  옛 jti 재사용 = 탈취 신호 → family 폐기 + 401 `token_reuse_detected`.
- **fail-closed.** Redis 오류는 503으로 전파. 인증 계층에서 Redis 실패를 삼키지 말 것.
- 로그에 토큰 값/jti 금지 — user_id/sid까지만.
- 통합 테스트는 테스트별 랜덤 `redis_prefix`로 키스페이스 격리.

### 7.3 프론트엔드
- 서버 상태는 TanStack Query. API 호출은 `lib/api.ts` 한 곳.
- **access 토큰은 메모리 전용.** persist(`linenb-auth-v2`)는 user만. 복원은 `RequireAuth` silent refresh.
  **persist 스키마를 좁힐 땐 반드시 키 버전을 올릴 것** (M7에서 겪은 Critical).

### 7.4 공통
- TypeScript/Rust strict. `any`/`unwrap()` 금지 (src 한정).
- 한글 UI 텍스트는 컴포넌트 인라인. 시간은 서버 ISO 8601 UTC.

## 8. 위험 포인트

| 위험 | 한 줄 대응 |
|---|---|
| 동시 accept race | `BEGIN; SELECT ... FOR UPDATE` 후 status 검증 |
| 동시 refresh race | SessionStore rotation Lua CAS |
| refresh 탈취 | rotation 1회용 + 재사용 감지 시 family 폐기 (RFC 9700) |
| 폐기된 access 잔존 | extractor가 `deny:jti` + `deny:user` watermark 검사 |
| Redis 다운 | fail-closed 503 — `/readyz`에도 포함 |
| 전화번호 노출 | `status='matched'` 일 때만 응답 직렬화에 포함 |
| 이웃 격리 우회 | 모든 쿼리 `WHERE u.dong = ? AND u.line_no = ?` 강제 |
| FE 토큰 잔존 | localStorage에 토큰 저장 금지 |
| **k8s: 시크릿 평문** | Jenkinsfile 평문 실수 재발 금지 — **Secret** 사용 (impl2 회고 §3-2) |

## 9. 현재 상태와 다음 단계

- **앱**: M1~M7 완료 (64/64 tests, clippy clean). 소스는 impl2에서 그대로 가져옴.
- **직전 단계(impl2)**: Jenkins CI/CD 10 Phase 완주 — DooD, 앱 컨테이너화, 테스트 게이트,
  자동 배포, Poll SCM 트리거, 프론트 분리, monorepo 경로 필터. 기록은 `../impl2/cicd/`.
- **이번 단계(impl3)**: 위 전부를 **Kubernetes로 재구성**. 아직 시작 전 — `k8s/` 미생성.

### 개념 매핑 (impl2 → impl3에서 배울 것)

| impl2 (Docker/Jenkins) | impl3 (Kubernetes) |
|---|---|
| `docker run` 컨테이너 | **Deployment → Pod** (재시작·복제 기본 제공) |
| `-p 8080` 포트 공개 | **Service** + **Ingress** |
| `--network impl2_default` 이름 통신 | **Service DNS** (자동) |
| nginx 리버스 프록시 | **Ingress** (또는 nginx Deployment 유지) |
| `-e JWT_SECRET=...` (평문) | **Secret** / ConfigMap |
| mysql/redis 컨테이너 | **StatefulSet + PVC** |
| `--restart unless-stopped` | Deployment 기본 제공 |
| Jenkins가 `docker run`으로 배포 | `kubectl apply` / **Argo CD(GitOps)** |
| 이미지 로컬에만 | 로컬(OrbStack) 또는 레지스트리 |

> impl2 회고(`../impl2/cicd/phase-09-retrospective.md`)의 "실전 개선안"(재시작 정책·레지스트리·
> 시크릿 관리)이 **k8s에선 대부분 기본기**다 — 그 부족함을 겪었기에 학습 동기가 명확하다.

### 워크플로
`k8s/` 로드맵 합의 → Phase별 실습(사용자 직접 실행) → 노트 기록 → 커밋·push (`zorba1029/lineup3`).

## 10. 메모

- 카테고리 enum은 한글 그대로 DB 저장: `공구 | 주방 | 오락 | 전자기기 | 가전 | 기타`.
- request `status`: `open | matched | expired | cancelled` / offer: `pending | accepted | rejected | cancelled`.
- 세션은 DB가 아니라 Redis: `sess:{sid}` / `user_sess:{uid}` / `deny:jti:{jti}` / `deny:user:{uid}` — 전부 TTL 자멸.
- 본인 글에는 offer 불가 ─ 서버 강제 + UI 숨김 (이중 가드).
- 데모 계정: hong/kim/lee/park (pw 전부 1234, 같은 01라인).
- 앱 이미지: `backend` 멀티스테이지(rust→debian-slim, ~106MB) / `frontend`(node→nginx, ~63MB).
  frontend는 `VITE_API_BASE=/api/v1` 상대경로로 빌드 → 프록시 경유 (CORS 회피).

---

막히면 k8s는 `k8s/README.md` → `../impl2/cicd/README.md`(대조), 앱은 PLAN2.md(인증)·PLAN.md(도메인) 순으로.
