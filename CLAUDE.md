# CLAUDE.md ─ 라인이웃(옆집마켓) impl3 : Kubernetes 실습 컨텍스트
(Sep. 7, 2026)

이 파일은 **Claude Code가 세션 시작 시 자동으로 읽는** 프로젝트 안내서다.

## 1. 이 repo의 정체

같은 아파트 동·라인 이웃 간 즉시 물품 대여 매칭 모바일 웹. 앱 기능은 **M7까지 완성**
(Redis 기반 토큰 수명주기 — httpOnly refresh 쿠키, rotation + 재사용 감지, 즉시 무효화).

이 repo(`zorba1029/lineup3`)는 Jenkins CI/CD를 완주한 `zorba1029/lineup2`(= `../impl2`)에서 fork했다.
**`../impl2`는 읽기 전용 참조** — 수정 금지, 이 repo 작업에 끌어들이지 않는다.

> **impl3의 목적: 로컬 개발부터 CI/CD·배포까지 전 과정을 Kubernetes로 재구성하는 실습.**
> 앱 소스(backend/frontend)는 그대로 두고 **배포·운영 방식만** k8s로 옮긴다.
> 로컬 맥북 + **OrbStack 내장 Kubernetes**로 전부 진행한다.

## 2. 필수 참조 문서

1. **`./k8s/README.md`** ─ **k8s 실습 로드맵·확정 결정·진행 로그. 진행 상황의 진실. 먼저 읽을 것.**
2. **`./PLAN2.md`** ─ M7 인증 설계 & ADR. Redis 세션(→ backend가 stateless인 근거), expire 태스크.
3. **`./PLAN.md`** ─ M1~M6 도메인 플랜 (엔티티, DDL, REST API).
4. **`./access-refresh-token2.md`** ─ 인증 구현 위치 참조 (file:line).

(Jenkins CI/CD 실습 기록은 `../impl2/cicd/`에 있으나, 대조가 필요할 때만 본다.)

## 3. 기술 스택

| Layer | 의존성 |
|---|---|
| Frontend | React 18, TypeScript, Vite, Tailwind 3, React Router 6, TanStack Query 5, Zustand 4 |
| Backend  | Rust, axum 0.7, sqlx 0.8 (mysql), redis 0.27, jsonwebtoken 9, argon2, uuid v7, tokio |
| Store    | MySQL 8 (도메인) · Redis 7 (세션/denylist — AOF 없음) |
| 이미지   | 멀티스테이지 Dockerfile — backend: rust→debian-slim(~106MB) / frontend: node→nginx(~63MB) |
| **플랫폼** | **Kubernetes (OrbStack 내장 k3s 1.35) · kubectl 1.35 (brew `kubernetes-cli@1.35` alias, Kustomize 내장) · Gateway API + Envoy Gateway 1.9 (Phase 7) · Argo CD (Phase 9)** |

## 4. 디렉토리 (정리 완료 — k8s 집중)

```
impl3/
├── CLAUDE.md · README.md
├── PLAN.md · PLAN2.md · access-refresh-token2.md   # 앱 설계의 진실
├── docker-compose.yml          # mysql+redis+adminer — 로컬 개발 fallback (Phase 3 이후 k8s로 대체)
├── k8s/                        # ⬅ 실습 산출물: README(로드맵·로그) + Phase 노트 + 매니페스트
├── backend/                    # Rust axum · Dockerfile · .dockerignore
│   ├── migrations/0001_init.sql
│   ├── tests/                  # #[sqlx::test] 통합 (라이브 MySQL root + Redis 필요)
│   └── src/ auth/{jwt,extractor,session,cookie}.rs · routes/ · tasks/expire.rs · …
└── frontend/                   # React/Vite · Dockerfile(nginx) · nginx.conf(/api 프록시)
```

이전 단계 자산(`cicd/`·`infra/`·`aws-deploy/`·`docs/`·dev-log)은 **의도적으로 제거**했다 — impl2에 보존.

## 5. 자주 쓰는 명령어

```bash
# ── 로컬 개발 (k8s 없이) ─────────────────────────────────
docker compose up -d mysql redis          # 3306 + 6379
cd backend && cargo run                   # :8080   /  cd frontend && pnpm dev  # :5173
cargo test --lib                                                  # 단위 39
DATABASE_URL=mysql://root:dev@localhost:3306/linenb cargo test    # 전체 70 (MySQL root + Redis 필요 — k8s의 것을 port-forward해도 됨)
cargo clippy --all-targets -- -D warnings                         # 커밋 게이트

# ── Kubernetes (OrbStack 내장) ──────────────────────────
# OrbStack 설정 → Kubernetes 토글 ON 후:
kubectl config current-context            # → orbstack
kubectl get nodes ; kubectl get pods -A
# 이미지: git SHA 태그 → localhost:5050 push (Phase 8)
SHA=$(git rev-parse --short HEAD) && docker build -t localhost:5050/linenb-backend:$SHA backend/ && docker push localhost:5050/linenb-backend:$SHA
curl -s localhost:5050/v2/_catalog
# ── CI/CD (Phase 9 이후) ────────────────────────────────
# 이미지 태그의 진실 = k8s/manifests/kustomization.yaml images.newTag (Jenkins가 commit) → 작업 전 git pull --ff-only
# kubectl kustomize k8s/manifests | grep image:   # 렌더링 확인.  kubectl apply/-k는 하지 않음(Argo tracking 훼손), 영구 변경은 git → Argo CD
kubectl get application -n argocd                     # Synced/Healthy
kubectl port-forward svc/argocd-server -n argocd 8443:443   # UI https://localhost:8443 (admin)
# Jenkins http://localhost:8090  잡 lineup3-backend / lineup3-frontend (pollSCM 2분)
# (매니페스트 적용 명령은 k8s/README.md 및 Phase 노트에 누적)
```

## 6. 진행 방식 (실습 학습 — 반드시 지킬 것)

이 repo의 k8s 작업은 **사용자가 직접 손으로 익히는 실습**이다.

- **Claude가 자동으로 다 처리하지 않는다.** 단계별로 하나씩 — 사용자가 명령을 직접 실행하고 결과를
  보고하면 다음 단계를 안내한다. 한 번에 여러 단계를 몰아서 주지 않는다.
- **매니페스트(YAML)·설정 파일은 사용자가 직접 작성한다.** Claude는 내용과 각 줄의 의미를 설명한다.
  (노트·기록 문서는 Claude가 작성한다.)
- 각 명령·개념은 **"왜 이렇게 하는가"** 를 표·다이어그램으로 곁들여 설명한다.
- **실패도 학습 기회** — 미리 막지 말고 겪게 한 뒤 원인을 짚는다.
- Phase마다 `k8s/phase-NN-*.md` 노트를 남기고 `k8s/README.md` 체크리스트·로그를 갱신한다.

## 7. 앱 컨벤션 (변경 금지 — k8s 작업 중 앱 코드를 건드릴 때)

- 모든 Redis 명령은 `auth/session.rs`(SessionStore) 안에만. routes에서 Redis 직접 호출 금지.
- 권한 격리는 모든 쿼리에 강제: `WHERE u.dong = ? AND u.line_no = ?`
- refresh 토큰은 httpOnly 쿠키로만. rotation 1회용, 재사용 감지 시 family 폐기. fail-closed(503).
- access 토큰은 FE 메모리 전용. persist(`linenb-auth-v2`)는 user만.
- TypeScript/Rust strict. `any`/`unwrap()` 금지(src). `cargo clippy -D warnings` clean이 커밋 게이트.
- **k8s에서 시크릿은 반드시 Secret** — impl2에서 Jenkinsfile에 JWT_SECRET을 평문으로 박았던 실수 재발 금지.

## 8. 현재 상태와 다음 단계

- **앱**: M1~M7 완료 (70/70 tests — Phase 5에서 expire 분리 테스트 6개 추가). **k8s: Phase 1~7 완료**(클러스터 · Redis · MySQL StatefulSet · backend ×3 + probe + seed · expire CronJob · frontend ×2 · **Gateway API(Envoy Gateway)** 입구 `http://192.168.139.2` — `/api`→backend 요청 단위 LB, `/`→frontend) · **로컬 레지스트리 `localhost:5050`** (매니페스트 `image:` 전부 레지스트리 경로) · **CI/CD 완성: Jenkins(`ci/Jenkinsfile.*`) → `localhost:5050` push → 매니페스트 태그 commit → Argo CD(`k8s/argocd/`) 자동 sync** · **Kustomize**(`k8s/manifests/kustomization.yaml`의 `images.newTag`가 태그의 진실, Jenkins가 `kustomize edit set image`로 갱신) · **Phase 11 회고 완료 — 실습 종료.** 남은 선택 과제(멀티 노드, Secret 대안, sync hook 등)는 `k8s/phase-11-retro.md` §6. 진행 상황은 `k8s/README.md` 체크리스트가 진실.
- **확정된 설계 결정**(논의 완료, `k8s/README.md`에 상세):
  - 모놀리스 유지 — MSA 분할 안 함 ("modular monolith first, split when there's a real reason")
  - **backend `replicas: 3` + Service 로드밸런싱** → Redis 세션 덕에 stateless라 그냥 됨을 확인
  - **expire 태스크 중복(replica 수만큼) → CronJob 분리** ★ 실전 함정 학습
  - **CI/CD = Jenkins(CI: 빌드·push·태그 갱신) + Argo CD(CD: GitOps)** — 현재 업계 표준
  - 이미지: 로컬 이미지로 시작 → Phase 8 로컬 레지스트리 `registry:2`(`localhost:5050`, 맥 5000은 AirPlay 점유), 불변 태그 = git SHA
  - 매니페스트: 순수 YAML + Kustomize `images:`(Phase 10). 오버레이는 미도입. Helm은 안 함

### impl2 → impl3 개념 매핑

| impl2 (Docker/Jenkins) | impl3 (Kubernetes) |
|---|---|
| `docker run` | Deployment → Pod |
| `-p 8080` | Service + Gateway API |
| `--network` 이름 통신 | Service DNS |
| nginx 리버스 프록시 | Gateway + HTTPRoute (ingress-nginx 은퇴 → Ingress 안 씀) |
| `-e JWT_SECRET=…` 평문 | Secret / ConfigMap |
| mysql/redis 컨테이너 | StatefulSet + PVC |
| Jenkins가 `docker run` 배포 | Argo CD GitOps 동기화 |

### 워크플로
`k8s/README.md` 로드맵 → Phase별 실습(사용자 직접) → 노트 기록 → 커밋·push (`zorba1029/lineup3`, **private**).
앱 코드 push → Jenkins가 빌드·push·매니페스트 commit → Argo CD가 배포. `ci/`는 Jenkins, `k8s/manifests/`는 Argo가 읽는다 — 둘 다 GitHub만 본다.

## 9. 메모

- 데모 계정: hong/kim/lee/park (pw 1234, 같은 01라인). 카테고리 enum 한글 저장.
- 세션은 Redis: `sess:{sid}` / `user_sess:{uid}` / `deny:jti:{jti}` / `deny:user:{uid}` — TTL 자멸.
- backend는 시작 시 `sqlx::migrate!`로 자동 마이그레이션 → k8s에서 새 DB여도 됨. seed는 `--bin seed`.
- `tasks/expire.rs` = `run_once`(1회 UPDATE) + 60초 루프 `spawn`. 루프는 `EXPIRE_TASK`(기본 true)로 끔. k8s에서는 `EXPIRE_TASK=false` + CronJob `expire`(`--bin expire`, 매분)가 담당 — Phase 5에서 replica 중복 해결.
- frontend는 `VITE_API_BASE=/api/v1` 상대경로 빌드. k8s에서는 Gateway HTTPRoute가 `/api`를 backend로 직접 보내므로 nginx `/api` 프록시(업스트림 `backend:8080`)는 안 타는 경로 — 로컬 docker/port-forward용으로만 남김.

---

막히면 `k8s/README.md` → 해당 Phase 노트 → PLAN2.md(인증)·PLAN.md(도메인) 순으로.
