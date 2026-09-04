# Phase 3 — 백엔드 컨테이너화 (멀티스테이지 Dockerfile)

**목표**: Rust 백엔드를 Docker 이미지로 만들고, **손으로** 빌드·실행해서 기존 mysql/redis 컨테이너와
연동되는 것까지 확인. (Jenkins 자동화는 Phase 4 — 먼저 사람이 할 줄 알아야 자동화도 이해된다.)
**이번 Phase에서 경험하는 것**: 멀티스테이지 빌드, `.dockerignore`, 컨테이너 간 네트워킹,
환경변수 주입, 스모크 테스트.

## 이 프로젝트에 유리한 사실 (사전 조사 결과)

- **빌드에 DB 불필요** — 컴파일타임 sqlx 매크로(`query!`)를 안 쓰고 런타임 쿼리만 씀 → 순수 `cargo build`
- **마이그레이션 자동** — `sqlx::migrate!("./migrations")`가 SQL을 바이너리에 내장. 컨테이너가 뜰 때
  DB에 스스로 마이그레이션 적용 → 런타임 이미지엔 migrations 폴더도 불필요
- 서버 바이너리명 `linenb-backend`, `0.0.0.0:8080` 바인드
- 필수 env: `DATABASE_URL`, `JWT_SECRET` (나머지는 기본값)

---

## 개념 — 왜 멀티스테이지인가

Rust는 컴파일 언어라 **빌드 도구(툴체인)는 무겁고(~1.5GB), 결과물(바이너리)은 가볍다.** 한 이미지에
다 넣으면 2GB+ 뚱뚱이가 된다. 그래서 **2단계**로 나눈다:

| Stage | 이미지 | 하는 일 | 최종 이미지에 포함? |
|---|---|---|---|
| **builder** | `rust:1-bookworm` (~1.5GB) | 소스 컴파일 → release 바이너리 | ❌ 버려짐 |
| **runtime** | `debian:bookworm-slim` (~75MB) | builder에서 **바이너리만** 복사해 실행 | ✅ 이것만 남음 |

핵심: `COPY --from=builder`로 **컴파일 결과물만** 가져온다. 컴파일러·소스·`target/`은 최종 이미지에
안 들어간다 → 작고(수십~수백MB) 안전한(소스/툴체인 없음) 운영 이미지.

> **builder와 runtime의 OS를 맞춘다** — 둘 다 `bookworm`(Debian 12). glibc 버전이 같아야 builder가
> 만든 바이너리가 runtime에서 실행된다. (섞으면 `version GLIBC_x.xx not found` 에러)

---

## STEP 3.1a — `backend/Dockerfile` 직접 작성

`backend/Dockerfile` 파일을 만들어 작성한다:

```dockerfile
# ===== Stage 1: builder — Rust 툴체인으로 컴파일 =====
FROM rust:1-bookworm AS builder
WORKDIR /app

# 소스 전체 복사 (target/ 등은 .dockerignore로 제외됨 — STEP 3.1b)
COPY . .

# release 바이너리 빌드 (서버만; seed는 필요 시 --bin seed 추가)
RUN cargo build --release --bin linenb-backend

# ===== Stage 2: runtime — 바이너리만 담은 슬림 이미지 =====
FROM debian:bookworm-slim
WORKDIR /app

# builder에서 컴파일된 바이너리만 가져온다
COPY --from=builder /app/target/release/linenb-backend /usr/local/bin/linenb-backend

EXPOSE 8080
CMD ["linenb-backend"]
```

| 조각 | 의미 |
|---|---|
| `FROM rust:1-bookworm AS builder` | 1단계에 `builder` 별칭 부여 |
| `WORKDIR /app` | 작업 디렉토리(없으면 생성) |
| `COPY . .` | 빌드 컨텍스트(backend/)를 이미지로 복사 |
| `cargo build --release --bin linenb-backend` | 최적화 빌드, 서버 바이너리 지정 |
| `FROM debian:bookworm-slim` | 2단계 시작 — 여기부터가 최종 이미지 |
| `COPY --from=builder ...` | **1단계 결과물만** 복사 (멀티스테이지 핵심) |
| `EXPOSE 8080` | 문서화용 포트 표기 (실제 공개는 `run -p`) |
| `CMD ["linenb-backend"]` | 컨테이너 시작 시 실행할 명령 |

> **왜 ca-certificates 등을 안 넣나** — 이 앱은 MySQL/Redis에 평문(로컬)으로만 접속하고 외부 HTTPS
> 호출이 없다. 그래서 runtime은 최소로 유지. 훗날 DB TLS나 외부 API를 붙이면 그때
> `ca-certificates`를 추가한다.

## STEP 3.1b — `backend/.dockerignore` 직접 작성

`COPY . .`는 컨텍스트를 **통째로** 이미지로 보낸다. `target/`(빌드 산출물, 수 GB)이 그대로 딸려가면
빌드가 엄청 느려지고 캐시도 깨진다. 반드시 제외:

`backend/.dockerignore` 작성:

```
target/
.env
tests/
```

| 항목 | 왜 제외 |
|---|---|
| `target/` | 로컬 빌드 산출물(수 GB). 컨테이너 안에서 새로 빌드하므로 불필요 — **가장 중요** |
| `.env` | 로컬 시크릿. 이미지에 구워지면 안 됨 (env는 `run -e`로 주입) |
| `tests/` | 통합 테스트는 이미지 빌드에 불필요 (테스트는 Phase 5에서 CI가 별도 실행) |

## STEP 3.2 — 이미지 빌드 (손으로)

impl2 루트에서:

```bash
docker build -t linenb-backend:local backend
```

- `backend` = 빌드 컨텍스트(Dockerfile이 여기 있음)
- `:local` = 태그. 로컬 수동 빌드본임을 표시 (Jenkins 빌드본과 구분)
- 최초 빌드는 **의존성 수백 개 컴파일로 3~8분** 소요. 이후 소스만 바뀌면 캐시로 빨라짐

---

## STEP 3.3 — 컨테이너 실행 + 스모크 테스트

기존 mysql/redis와 **같은 네트워크(`impl2_default`)** 에 붙여 실행한다. 그래야 컨테이너 이름으로
서로를 찾는다.

```bash
docker run -d \
  --name linenb-backend \
  --network impl2_default \
  -p 8080:8080 \
  -e DATABASE_URL=mysql://linenb:dev@linenb-mysql:3306/linenb \
  -e REDIS_URL=redis://linenb-redis:6379 \
  -e JWT_SECRET=local-dev-secret-at-least-32-bytes-long \
  -e JWT_ACCESS_TTL_SEC=900 \
  -e JWT_REFRESH_TTL_SEC=2592000 \
  -e CORS_ORIGIN=http://localhost:5173 \
  -e COOKIE_SECURE=false \
  linenb-backend:local
```

| 옵션 | 뜻 |
|---|---|
| `--network impl2_default` | 기존 compose 네트워크에 합류 → `linenb-mysql`/`linenb-redis` 이름으로 접속 가능 |
| `-e DATABASE_URL=...@linenb-mysql:3306...` | **host가 컨테이너 이름** (localhost 아님!) |
| `-e REDIS_URL=...@linenb-redis:6379` | 마찬가지로 redis 컨테이너 이름 |
| `-p 8080:8080` | host 8080 → 컨테이너 8080 (Jenkins 8090과 안 겹침) |

검증:

```bash
# 1) 로그 — 마이그레이션 적용 + "listening" 확인
docker logs linenb-backend

# 2) 헬스 (프로세스 살아있음)
curl -s http://localhost:8080/healthz

# 3) 레디 (MySQL+Redis 둘 다 정상일 때만 ready)
curl -s http://localhost:8080/readyz
```

`/readyz`가 `ready`를 반환하면 **컨테이너화 성공** — 앱이 mysql/redis와 정상 연동된다는 뜻.

> (선택) 데모 데이터: seed 바이너리는 이 이미지에 없다. 필요하면 Phase 5 이후 별도로 다룬다.
> 지금은 빈 DB라도 `/readyz`만 통과하면 목표 달성.

---

## 완료 기준

- [ ] `docker build`로 `linenb-backend:local` 이미지 생성
- [ ] 최종 이미지 크기가 수백 MB 이하 (`docker images linenb-backend`) — 멀티스테이지 효과
- [ ] 컨테이너 실행 후 `curl localhost:8080/readyz` → `ready`

## 자주 겪는 문제

| 증상 | 원인/해결 |
|---|---|
| 빌드가 비정상적으로 느리고 컨텍스트 전송이 큼 | `.dockerignore`에 `target/` 빠짐 |
| `GLIBC_x.xx not found` (실행 시) | builder/runtime OS 불일치 — 둘 다 `bookworm`인지 확인 |
| `/readyz`가 not ready | DB/Redis 접속 실패. `docker logs`로 원인 확인, `--network`·host 이름(`linenb-mysql`) 점검 |
| `Connection refused` mysql | mysql 컨테이너가 안 떠 있음 → `docker compose up -d mysql redis` |
| 8080 포트 충돌 | 로컬에서 개발 서버가 8080 점유 중. 끄거나 `-p 8081:8080` |

## 실행 기록 (직접 채우기)

- 이미지 크기 (`docker images linenb-backend`):
- 빌드 소요 시간:
- `/readyz` 응답:
- 겪은 이슈 / 메모:
