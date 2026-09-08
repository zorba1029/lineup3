# Phase 4 — Backend: Deployment + ConfigMap/Secret + probe + seed Job (2026-09-08)

backend를 Deployment(replicas 1)로 올려 Phase 2·3의 `redis`·`mysql` 이름을 처음 실제로 쓰고, 설정을 ConfigMap/Secret으로
분리하고, **probe가 없을 때와 있을 때**를 같은 장애(MySQL 다운)로 대비해 본 뒤, Dockerfile에 seed 바이너리를 넣어
**impl3에서 나온 첫 이미지**(`linenb-backend:7213ff1`)로 seed Job과 Deployment를 돌렸다. 로그인 API 200.

## 결과 요약

| 항목 | 결과 |
|---|---|
| 매니페스트 | `k8s/manifests/backend/{configmap,deployment,service}.yaml`, `secret.yaml`(미커밋)+`.example`, **`k8s/jobs/seed-job.yaml`** |
| 이미지 | `linenb-backend:22`(impl2 Jenkins, 소스 동일 확인) → **`linenb-backend:7213ff1`**(impl3, git SHA 태그, seed 포함) |
| 환경변수 | ConfigMap `backend-config`(6개) + Secret `backend-secret`(JWT_SECRET) + `DATABASE_URL`은 `mysql-secret` 재사용해 `$(MYSQL_PASSWORD)`로 조립 |
| probe | readiness `/readyz`(DB+Redis ping) 5s×2 · liveness `/healthz` 10s |
| 검증 | 기동 로그 4줄 순서대로 · 마이그레이션이 빈 DB에 테이블 4개 · port-forward 로그인 401(seed 전) → **200**(seed 후) |
| 실험 | MySQL 다운 시 probe 없음: Endpoint 유지(장애 전파) / 있음: `ready=false`, RESTARTS 0, 복구 시 자동 복귀 |

## 4-1. ConfigMap + Secret

| 환경변수 | 둘 곳 |
|---|---|
| `REDIS_URL=redis://redis:6379`, `BIND_ADDR`, `CORS_ORIGIN`, `JWT_*_TTL_SEC`, `RUST_LOG` | ConfigMap `backend-config` |
| `JWT_SECRET` (`openssl rand -base64 32`) | Secret `backend-secret` (git 제외, `.yaml.example`만 커밋) |
| `DATABASE_URL` | Deployment에서 조립 (아래) — 비밀번호를 두 Secret에 중복 저장하지 않음 |

- ConfigMap `data:`는 **값이 전부 문자열** → `"900"`처럼 숫자도 따옴표
- ConfigMap/Secret은 구조가 같고 취급만 다름: RBAC 분리, 노드 tmpfs, describe에 값 미표시
- **env로 주입된 값은 Pod 기동 시 1회 읽힘.** ConfigMap을 바꿔도 도는 Pod엔 반영 안 됨 → `rollout restart` 필요
- `kube-root-ca.crt`는 k8s가 모든 namespace에 자동 생성(API 서버 CA)
- 겪은 실수: `RUST_LOG: info,sqlx=wran,…` 오타 → EnvFilter가 변수 전체를 버리고 기본값 사용. 지금은 결과가 같아 티가 안 남

## 4-2. Deployment + Service `backend`

환경변수 주입 3방식을 한 Deployment에서:

```yaml
env:
  - name: MYSQL_PASSWORD           # ① 특정 키 하나 (mysql-secret 재사용)
    valueFrom: {secretKeyRef: {name: mysql-secret, key: MYSQL_PASSWORD}}
  - name: DATABASE_URL             # ② 앞서 정의된 변수로 조립 — 순서 중요
    value: mysql://linenb:$(MYSQL_PASSWORD)@mysql:3306/linenb
envFrom:                           # ③ 통째로
  - configMapRef: {name: backend-config}
  - secretRef:    {name: backend-secret}
```

- `describe pod`에는 `$(MYSQL_PASSWORD)` **치환 전** 문자열 → 비밀번호가 describe로 새지 않음. 컨테이너 안에서만 치환
- `env`와 `envFrom` 충돌 시 `env` 우선
- Service 이름은 `redis`·`mysql`과 맞춰 **`backend`**. frontend nginx가 찾는 `linenb-backend`는 Phase 6에서
  (Service는 selector일 뿐이라 같은 Pod를 가리키는 Service를 하나 더 두는 것도 가능)
- 옛 RS는 replicas 0으로 보관(기본 10개) → `rollout undo`용
- `/var/run/secrets/kubernetes.io/serviceaccount` 마운트는 자동 주입 API 토큰. 이 앱은 안 씀

**겪은 실수**: `BATABASE_URL` 오타 → CrashLoopBackOff. `kubectl logs deploy/backend` → `DATABASE_URL not set`.
Phase 2의 들여쓰기는 API 서버가 스키마로 잡아 줬지만 **값의 의미**는 못 잡는다. 앱이 필수 env 없음을 즉시 명확히 죽어 준 덕에
로그 한 줄로 끝남. CrashLoopBackOff 중에도 `logs`는 직전 인스턴스 출력을 보여 준다.

## 4-3. 검증

```bash
kubectl exec mysql-0 -- mysql -ulinenb -pdev linenb -e "SHOW TABLES; SELECT version, description FROM _sqlx_migrations;"
kubectl port-forward svc/backend 8080:8080          # Pod가 아닌 Service에. 단 시작 시 고른 Pod에 고정 → Pod 바뀌면 끊김
curl -s localhost:8080/healthz ; curl -s localhost:8080/readyz
curl -s -X POST localhost:8080/api/v1/auth/login -H 'Content-Type: application/json' -d '{"username":"hong","password":"1234"}'
# → seed 전 401 = HTTP→라우터→DB 조회까지 도달한 증거
```

`HTTP 000`은 "응답 없음"이 아니라 **연결 실패**(port-forward가 안 떠 있음).

## 4-4. probe — 같은 장애를 probe 유무로 대비

| probe | 질문 | 실패 시 | 엔드포인트 |
|---|---|---|---|
| readiness | 트래픽 받아도 되나? | **Endpoint 제외** (Pod 유지) | `/readyz` — DB+Redis ping, 실패 503 |
| liveness | 프로세스가 멈췄나? | **컨테이너 재시작** | `/healthz` — 무조건 200 |

**liveness에 의존성 체크를 넣으면 안 된다.** DB 잠깐 죽으면 backend 재시작 폭풍 + CrashLoop. 의존성 = readiness, 자기 자신 = liveness.

```bash
kubectl scale sts mysql --replicas=0      # PVC는 남음
```

| | (A) probe 없음 | (D) probe 있음 |
|---|---|---|
| backend Pod | `1/1` 그대로 | `1/1 → 0/1`, **RESTARTS 0** |
| EndpointSlice | IP 그대로 → Service가 고장난 backend로 트래픽 | `ready=false` → 차단 |
| Events | 없음 | `Readiness probe failed: 503` |
| MySQL 복구 | 변화 없음 | 다음 probe 성공 → `1/1` 자동 복귀 (재시작 없이) |

```bash
kubectl get endpointslices -l kubernetes.io/service-name=backend \
  -o jsonpath='{range .items[*].endpoints[*]}{.addresses[0]} ready={.conditions.ready}{"\n"}{end}'
```

### MySQL 다운 상태에서 probe 적용 → 롤아웃이 멈추는 안전장치

- 새 Pod: 기동 시 `db::connect` 실패 → CrashLoopBackOff (기동 의존성은 probe로 못 막음, "let it crash")
- 옛 Pod: **새 Pod가 Ready 되기 전엔 안 지움** (replicas 1 → maxUnavailable 0) → `rollout status`: "1 old replicas are pending termination"
- 배포는 멈추지만 서비스는 안 내려감. (아이러니: 옛 Pod도 사실 고장인데 probe가 없어 k8s는 모름)
- CrashLoop backoff 10→20→40→80→160s. `kubectl delete pod <죽는 것>`으로 리셋 가능
- MySQL 복구 → 새 Pod `0/1 Running` → readiness 통과 → `1/1` → 그제야 옛 Pod Terminating
- 옛 Pod가 `Error`로 종료: backend에 graceful shutdown 없음(SIGTERM에 비정상 종료 코드). 진행 중 요청 끊길 수 있음 → **Phase 7에서 재검토**

## 4-5. seed Job — impl3에서 나온 첫 이미지

- `linenb-backend:22`는 impl2 Jenkins 빌드. `diff -rq ../impl2/backend backend`로 **소스 동일** 확인 후 대여. 정상 경로는
  `lineup3 소스 → 빌드 → 이미지 → 태그`이며 여기서 앞 두 단계를 채움
- Dockerfile: `cargo build --release --bin linenb-backend --bin seed` + `COPY … /usr/local/bin/seed`. `CMD`는 그대로 →
  **이미지 하나, 역할 둘**(Deployment=서버, Job=`command: ["seed"]`)
- 태그 = 이미지를 만든 커밋: Dockerfile 변경을 먼저 커밋 → `docker build -t linenb-backend:$(git rev-parse --short HEAD)`
  → **`7213ff1`**. `latest` 안 씀

`k8s/jobs/seed-job.yaml` — `manifests/` **밖**인 이유: Argo CD는 git↔클러스터를 계속 맞추므로 TTL로 사라진 Job을
"드리프트"로 보고 재생성·재실행. 일회성 작업은 Argo CD sync hook(Phase 9)로.

| 필드 | 의미 |
|---|---|
| `batch/v1` Job | run-to-completion. `selector`는 자동 생성 |
| `restartPolicy: Never` | Job은 `Always` 불허. `Never`/`OnFailure` |
| `backoffLimit: 3` | 실패 재시도 상한 |
| `ttlSecondsAfterFinished: 600` | 완료 후 Job·Pod 자동 삭제 |
| `command: ["seed"]` | 이미지에 ENTRYPOINT가 없어 `command`가 곧 프로세스 (Phase 3 mysql은 ENTRYPOINT 스크립트가 있어 `args`) |
| 재실행 | Job template은 불변 → `delete job seed` 후 재적용 |

```bash
kubectl apply -f k8s/jobs/seed-job.yaml ; kubectl get jobs -w ; kubectl logs job/seed
# seed: 사용자 4명 / 요청 5건 / offer 2건 입력 완료.
```

Deployment `image:`도 `7213ff1`로 → 롤링 업데이트 → 로그인 **200** + accessToken(`sid` = Redis 세션).

## 잔 실수 모음

- `kubectl get rs,pods -w` → `-w`는 리소스 타입 하나만
- zsh에서 `custom-columns=…[0]…` → `[0]`이 glob → 따옴표 필요
- 편집기 저장 전에 apply → `unchanged`. `configured`가 나와야 반영된 것

## 다음 Phase로 넘기는 것

- **Phase 5**: `replicas: 3` → Service LB 확인 → `tasks/expire.rs`가 3번 도는 것 발견 → CronJob 분리
- **Phase 6**: frontend nginx `linenb-backend` — Service 추가 vs nginx.conf 수정 vs Ingress로 `/api`
- **Phase 7**: graceful shutdown 부재(옛 Pod `Error` 종료), `terminationGracePeriodSeconds`, `preStop`
- **Phase 9**: seed Job → Argo CD sync hook. Secret 선주입 한계
