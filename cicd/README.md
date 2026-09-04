# 라인이웃 — Jenkins CI/CD 실습 로드맵

로컬 맥북에서 **Jenkins 설치부터 파이프라인까지 실전처럼 손으로** 밟아보는 학습 기록.
진행 방식: Claude는 가이드(설명 + 실행할 명령 제공), 실행은 사용자가 직접. 각 Phase 완료 시 체크.

## 목표

- Jenkins를 **Docker 컨테이너**로 운영하며 CI/CD 전 과정을 실전처럼 경험
- 앱(backend/frontend)을 **컨테이너화**하고 Jenkins 파이프라인으로 빌드·배포
- DB(MySQL)·Redis는 기존처럼 Docker (`../docker-compose.yml`)
- 실전 관행대로 **backend / frontend 파이프라인을 분리** (수명주기가 다름)

## 현재 상태 (시작 시점)

| 항목 | 상태 |
|---|---|
| Docker / Compose | ✅ 있음 (Docker 29.4, Compose v5.1, OrbStack) |
| MySQL·Redis·Adminer | ✅ Docker (`docker-compose.yml`) |
| 앱 컨테이너화 | ❌ 없음 — 개발 시 backend/frontend는 로컬 터미널 실행 |
| Dockerfile (backend/frontend) | ❌ 없음 → Phase 3, 8에서 작성 |
| Jenkins | ❌ 미설치 → Phase 1에서 Docker로 설치 |

## 아키텍처 (완성 시)

```
┌──────────────────── 로컬 맥북 (Docker / OrbStack) ────────────────────┐
│                                                                        │
│   ┌─────────────┐    docker.sock (DooD)    ┌──────────────────────┐   │
│   │   Jenkins   │ ───────────────────────► │  host Docker 데몬     │   │
│   │ (컨테이너)  │   "이미지 빌드/컨테이너   │  - 앱 이미지 빌드     │   │
│   │  :8090      │    실행해줘"              │  - 앱 컨테이너 실행   │   │
│   └─────────────┘                          └──────────────────────┘   │
│         │ git clone                                  │                 │
│         ▼                                            ▼                 │
│   GitHub: zorba1029/lineup2          ┌───────────────────────────┐    │
│                                      │ linenb-mysql / linenb-redis│    │
│                                      │  (기존 compose)            │    │
│                                      └───────────────────────────┘    │
└────────────────────────────────────────────────────────────────────────┘
```

- **DooD (Docker-outside-of-Docker)**: Jenkins 컨테이너에 host의 `/var/run/docker.sock`을
  마운트 → Jenkins가 내리는 docker 명령을 host Docker 데몬이 실제로 수행. 로컬 학습의 표준.
- Jenkins UI는 host **8090** 포트 (앱 backend가 쓰는 8080과 충돌 방지).

## 기술 선택 (진행하며 이유 설명)

| 결정 | 선택 | 근거 |
|---|---|---|
| Jenkins의 Docker 접근 | **DooD** (socket 마운트) | 로컬 학습 표준, 기존 mysql/redis와 자연 연동 |
| 소스/트리거 | **수동 → Poll SCM** 점진 | 실전 감각을 단계적으로. Phase 4 수동, Phase 7 자동화 |
| 테스트 깊이 | **통합 전체 64개 + clippy** | "CI에서 DB 의존 테스트를 어떻게 돌리나"가 핵심 학습 |
| 파이프라인 분리 | **backend / frontend 별도 잡** | 실전 관행 (서비스 vs 정적자산) |

## Phase 체크리스트

- [x] **Phase 0** — 전체 그림 이해 + 로드맵 합의
- [x] **Phase 1** — Jenkins를 Docker 컨테이너로 띄우기 → [phase-01-run-jenkins.md](phase-01-run-jenkins.md)
- [x] **Phase 2** — Jenkins가 Docker를 쓸 수 있게 (DooD) → [phase-02-dood.md](phase-02-dood.md)
- [x] **Phase 3** — 백엔드 컨테이너화 (Dockerfile, 손으로 build/run 먼저) → [phase-03-backend-dockerfile.md](phase-03-backend-dockerfile.md)
- [x] **Phase 4** — 백엔드 파이프라인 (Jenkinsfile, 수동 트리거로 첫 성공) → [phase-04-backend-pipeline.md](phase-04-backend-pipeline.md)
- [x] **Phase 5** — 테스트 스테이지 (MySQL+Redis 붙여 통합 64개 + clippy) → [phase-05-test-stage.md](phase-05-test-stage.md)
- [x] **Phase 6** — 배포 + 스모크테스트 스테이지 (`/readyz`) → [phase-06-deploy-smoke.md](phase-06-deploy-smoke.md)
- [x] **Phase 7** — 트리거 자동화 (수동 → Poll SCM → 옵션 webhook) → [phase-07-triggers.md](phase-07-triggers.md)
- [x] **Phase 8** — 프론트엔드 파이프라인 (별도 잡, nginx) → [phase-08-frontend-pipeline.md](phase-08-frontend-pipeline.md)
- [x] **Phase 9** — 회고 (실전과의 차이: 레지스트리·자격증명·멀티환경) → [phase-09-retrospective.md](phase-09-retrospective.md)
- [x] **Phase 10 (보너스)** — monorepo 경로 필터 (불필요한 빌드 막기) → [phase-10-path-filters.md](phase-10-path-filters.md)

## 진행 로그

| 날짜 | Phase | 내용 |
|---|---|---|
| 2026-08-31 | 0 | 로드맵 합의, `cicd/` 디렉토리 생성 |
| 2026-08-31 | 1 | Jenkins `lts-jdk21` 컨테이너 기동(:8090), `jenkins_home` 볼륨, suggested plugins + 관리자 계정 생성 완료 |
| 2026-08-31 | 2 | `linenb-jenkins` 커스텀 이미지(docker CLI 포함) 직접 작성·빌드, `docker.sock` 마운트 + `-u root`로 재생성. `docker exec jenkins docker ps`로 host의 mysql/redis 확인 → DooD 성공. 볼륨 유지 확인 |
| 2026-08-31 | 3 | backend 멀티스테이지 `Dockerfile` + `.dockerignore` 직접 작성. `.dockerignore` 누락으로 5.47GB 컨텍스트 전송 겪고 수정(→2.53kB). 이미지 106MB. `impl2_default` 네트워크에 붙여 실행 → `/readyz` ready 확인 |
| 2026-08-31 | 4 | `cicd/Jenkinsfile.backend`(Declarative Pipeline) 작성·push. GitHub PAT → Jenkins Credentials(`github-lineup2`). Pipeline 잡 `linenb-backend`(SCM) 생성, Build Now #1 SUCCESS — clone→docker build(DooD)→`linenb-backend:1`. (Jenkins는 레거시 빌더라 로컬 BuildKit과 이미지 ID 상이) |
| 2026-08-31 | 5 | Test 스테이지: `rust` 이미지에 clippy 미포함→`rustup component add clippy` 선행. `jenkins_home` 볼륨 공유(DooD 워크스페이스 전달) + `impl2_default`로 통합테스트. **64 passed**. 품질게이트(테스트 실패 시 Build 스킵) 확인. ⚠️보안: phase-01에 Jenkins 관리자 비번이 c47f67a로 push됨→워킹트리 제거+비번 로테이션 권고 |
| 2026-08-31 | 6 | Deploy + Smoke test 스테이지. DooD로 host에 형제 컨테이너 배포(Phase3 수동본 대체), 일회용 `curlimages/curl`로 `/readyz`→OK. **5스테이지 그린 = CD 완성**(트리거는 아직 수동). JWT_SECRET 평문은 Phase 9에서 credentials로 개선 예정 |
| 2026-08-31 | 7 | `triggers { pollSCM('H/2 * * * *') }` 추가. "triggers는 최초 1회 실행 후 등록" 함정 확인. main.rs 변경 push → **"Started by an SCM change"** 자동 빌드 확인. **백엔드 CI/CD end-to-end 자동화 완성** |
| 2026-09-01 | 8 | 프론트 파이프라인(별도 잡): `node:20`+corepack pnpm — 최신 pnpm11이 Node22요구로 실패→`pnpm@10.30.3` 고정. nginx 멀티스테이지(정적+`/api` 리버스프록시→CORS 회피, SPA 폴백). `linenb-frontend:5` 4스테이지 그린, 브라우저 로그인 확인. 재부팅 후 backend 자동재시작 안됨(restart 정책 부재) 발견 |
| 2026-09-01 | 9 | 회고 작성. 전체 그림·개념 정리·실전 개선안 11개(재시작 정책·시크릿 credentials·레지스트리·원격배포·에이전트·캐시·webhook·롤백·정리·브랜치전략·히스토리 시크릿). **로드맵 9단계 전부 완료** |
| 2026-09-02 | 10 | (보너스) monorepo 경로 필터. ① Git Included Regions(잡별 `backend/.*`·`frontend/.*`)로 트리거 분리 — frontend push에 backend 안 뜸 확인(초기 double-trigger는 설정 적용 전 과도기였음). ② `when { changeset }`로 스테이지 필터 — Jenkinsfile-only 변경+Included Regions baseline 어긋나면 스킵되는 finicky함 목격, 실제 소스 변경 시 정상 실행 확인. 결론: **①이 신뢰 주 방어선, ②는 보조** |
