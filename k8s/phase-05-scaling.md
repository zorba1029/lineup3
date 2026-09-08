# Phase 5 — 스케일링: replicas 3 → LB → expire 중복 → CronJob ★ (2026-09-08)

backend를 `replicas: 3`으로 올려 Service가 요청을 세 Pod에 나누고 Redis 세션 덕에 어느 Pod가 받아도 인증이 통하는 것을
확인한 뒤, **`tasks/expire.rs`의 60초 루프가 Pod마다 돌아 UPDATE가 분당 3회** 나가는 함정을 로그로 잡았다.
앱에 `EXPIRE_TASK` 스위치와 1회 실행 바이너리 `expire`를 추가하고 k8s **CronJob**으로 분리해 분당 1회로 만들었다.

## 결과 요약

| 항목 | 결과 |
|---|---|
| 스케일 | Deployment `backend` replicas 1 → **3** (RS 그대로, Pod 2개 추가) |
| LB | 클러스터 안 curl Pod에서 9회 GET → 세 Pod에 4:3:2 분배, 전부 200 |
| 세션 | 로그인은 한 Pod, 인증 통과는 세 Pod — Redis 세션 = stateless (PLAN2 결정의 k8s 보상) |
| 함정 | `sqlx::query=debug`로 SQL 노출 → 3분에 `UPDATE requests …` **9회 (Pod당 3회)** |
| 해결 | 앱: `run_once` 추출 + `EXPIRE_TASK`(기본 true) + `--bin expire` / k8s: `EXPIRE_TASK: "false"` + CronJob `expire` (`* * * * *`, Forbid) |
| 검증 | backend Pod UPDATE **0회/3분**, CronJob Job 매분 1개 Succeeded(3~4초) |
| 이미지 | `linenb-backend:b4336e3` (서버·seed·expire 세 바이너리) |
| 테스트 | 64 → **70** (config 단위 4 + expire 통합 2), clippy clean |

## 5-1. ConfigMap 변경 + replicas 3 — "env는 기동 시 1회"를 몸으로

`RUST_LOG: info,sqlx=warn,sqlx::query=debug,tower_http=debug` (더 구체적인 타깃이 이김) + `replicas: 3` 동시 apply →

| 시점 | 관찰 |
|---|---|
| 직후 | 새 Pod 둘은 새 `RUST_LOG`, **옛 Pod만 옛 값** — replicas 변경은 template을 안 건드려 기존 Pod 유지. 같은 Deployment 안에 설정이 다른 Pod 혼재 |
| `kubectl rollout restart deploy/backend` | template에 재시작 시각 어노테이션 → 새 RS → 1/3, 2/3, "1 old pending termination" 순 무중단 교체 |
| `rollout status` 종료 직후 | Pod 6개 (옛 셋 Terminating 중). status는 "새 3개 Ready"에서 끝남 |

**규칙**: env로 주입한 ConfigMap/Secret은 기동 시 1회. 바꾸면 `rollout restart`. (5-4에서 이미지 태그를 같이 바꿀 땐 자동 롤아웃이라 불필요)

## 5-2. 로드밸런싱 · 세션

port-forward는 Pod 하나에 고정 → LB를 보려면 **클러스터 안에서** Service DNS로.

```bash
kubectl logs -l app=backend --prefix -f | grep --line-buffered "api/v1"     # 터미널 1: Pod 이름 접두어
kubectl run curl --rm -it --restart=Never --image=curlimages/curl -- sh -c '… 로그인 1회 → GET /api/v1/requests ×9 …'
```

- 로그인 POST → `n5qsm`; GET 9회 → `hcc9w` 4 · `gdn7x` 3 · `n5qsm` 2 (kube-proxy 연결 단위 무작위). **전부 200**
- GET에 `SELECT users`가 없음 → 인증은 JWT 서명(공유 `JWT_SECRET`) + Redis 세션 조회. 세션이 프로세스 메모리였다면 2/3는 401
- 로그의 `WHERE u.dong = ? AND u.line_no = ?` = CLAUDE.md §7 권한 격리가 실행되는 모습

## 5-3. expire 중복 발견 ★

`expire.rs`는 만료 행이 0이면 로그를 안 남긴다 → SQL 자체를 보이게 (`sqlx::query=debug`).

```bash
kubectl logs -l app=backend --prefix --tail=-1 --since=3m | grep -c "UPDATE requests"   # → 9 (Pod당 3)
```

**kubectl 함정**: `kubectl logs -l …`(selector)는 기본 **`--tail=10`**. Pod 이름 직접 지정은 전체. `--tail=-1`을 붙여야 함.
처음엔 readiness `SELECT 1`이 마지막 10줄을 차지해 0이 나왔다.

왜 문제인가:
- **에러가 없다.** 멱등 UPDATE라 2·3번째는 `rows_affected=0`으로 조용히 끝남. 모니터링에 안 잡힘
- **replicas에 비례.** 10개면 10배. 같은 인덱스 범위를 동시에 잠그려 듦
- **멱등이 아닌 작업이면 사고.** 푸시 알림·정산을 같은 방식으로 넣으면 그대로 N번

## 5-4. CronJob 분리

원칙: **요청을 받는 것은 여러 개, 시간에 따라 도는 것은 하나.** 대안(Redis 락 리더 선출)은 "타이머가 서버 안"이라는
구조가 그대로라 README 확정대로 CronJob.

### 앱 변경 (TDD: 테스트 먼저 → RED 확인 → 구현)

| 파일 | 변경 |
|---|---|
| `tasks/expire.rs` | UPDATE를 `pub async fn run_once(&pool) -> Result<u64>`로 추출. 루프는 이걸 호출 |
| `config.rs` | `expire_task: bool` ← `EXPIRE_TASK` (기본 `true` → 로컬 `cargo run` 무영향). 단위 테스트 4 |
| `main.rs` | `if cfg.expire_task { spawn } else { info!("expire task disabled …") }` |
| `src/bin/expire.rs` | DB 연결 → `run_once` → `expire: N request(s) marked expired` → 종료 |
| `tests/expire.rs` | 만료 open만 expired, fresh open·matched 불변 / 2회째 0행(멱등) — `#[sqlx::test]` |
| `Dockerfile` | `--bin expire` + COPY → **이미지 하나, 역할 셋** |

- 통합 테스트는 k8s의 MySQL(root)·Redis를 `port-forward`해서 실행 (`_sqlx_test` 관리 DB가 남음, 무해)
- `cargo fmt`가 무관한 파일 20개를 재포맷 → 되돌림. 이 코드베이스의 게이트는 clippy뿐, rustfmt 정리 이력 없음
- 커밋 `b4336e3` → `docker build -t linenb-backend:b4336e3`

### k8s 변경

- `configmap.yaml`: `EXPIRE_TASK: "false"` / `deployment.yaml`: `image: linenb-backend:b4336e3` (태그 변경 = 자동 롤아웃)
- `expire-cronjob.yaml` — 세 겹: `spec.jobTemplate.spec`(Job) → `.template.spec`(Pod)

| 필드 | 의미 |
|---|---|
| `schedule: "* * * * *"` | cron 5필드, 매분. 시간대는 컨트롤러(UTC), `timeZone`으로 지정 가능 |
| **`concurrencyPolicy: Forbid`** | 이전 Job이 돌고 있으면 이번 회차 건너뜀 — 싱글턴 보장. 기본 `Allow` |
| `successfulJobsHistoryLimit: 3` / `failed…: 3` | 완료 Job 보관 수. Job의 TTL 대신 |
| `jobTemplate.spec.backoffLimit: 2` | 회차 내 재시도. 어차피 1분 뒤 다음 회차 |
| `command: ["expire"]` | seed Job과 같은 원리 |

Job 이름 `expire-29814341`의 숫자 = epoch 기준 **분** 번호.

```bash
kubectl apply -f k8s/manifests/backend/        # 디렉토리째 — secret.yaml.example은 확장자 덕에 무시됨 (Phase 3)
kubectl logs deploy/backend | grep -i expire   # expire task disabled (EXPIRE_TASK=false)
kubectl get cronjob ; kubectl get jobs -w      # 매분 1개, Complete 1/1, 3~4s
kubectl logs -l job-name --prefix --tail=-1    # expire: 0 request(s) marked expired
kubectl logs -l app=backend --prefix --tail=-1 --since=3m | grep -c "UPDATE requests"   # → 0
```

## 잔 실수 모음

- `restartPlicy` 오타 → `unknown field …restartPlicy` (Phase 2와 같은 종류, 경로가 답)
- 편집기 저장 전 apply → `unchanged` (Phase 4에 이어 재발. `configured`를 확인하는 습관)
- awk `substr` 오프셋 — 개수가 핵심이라 그대로 둠

## 다음 Phase로 넘기는 것

- **운영 로그 레벨**: `sqlx::query=debug`·`tower_http=debug`는 실습용. Phase 5 끝에 `info,sqlx=warn,tower_http=info`로 복구 + `rollout restart`
- **Phase 6**: frontend Deployment ×2 + Service. nginx `linenb-backend` 업스트림 결정
- **Phase 7**: graceful shutdown(옛 Pod `Error` 종료) 재검토
