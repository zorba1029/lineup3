# 라인이웃 — Kubernetes 실습 로드맵
(Sep. 7, 2026)

로컬 맥북(**OrbStack 내장 Kubernetes**)에서 앱(backend/frontend/mysql/redis)과 CI/CD를 **k8s로 재구성**하는
실습 기록. 직전 단계(Jenkins CI/CD, `../impl2/cicd/`)와 같은 방식 — Claude는 가이드, 실행·매니페스트 작성은 사용자.

## 목표

- 앱 소스는 그대로, **배포·운영만 k8s로** 이전 (모놀리스 유지 — MSA 분할 안 함)
- k8s 핵심 개념을 워크로드별로 체득: Deployment · Service · StatefulSet/PVC · ConfigMap/Secret ·
  Job/CronJob · Ingress · probe · 롤링 업데이트
- **backend replicas + Service 로드밸런싱**, 그리고 스케일링이 드러내는 **expire 태스크 중복 → CronJob** 함정
- **GitOps CI/CD**: Jenkins(CI) + **Argo CD**(CD)

## 확정된 설계 결정 (논의 결과)

| 주제 | 결정 | 근거 |
|---|---|---|
| 순서 | **아래→위**: redis → mysql → backend → frontend → Ingress → CI/CD | 의존성 순서, 단순한 것부터 |
| 서비스 구조 | **모놀리스 유지**, MSA 분할 안 함 | k8s 가치는 서비스 개수가 아님. `accept` 트랜잭션 원자성 보존. "modular monolith first" |
| "많은 pod" | **replicas**(backend 3, frontend 2) + 워크로드 분리(Job/CronJob) → 15+ pod | MSA 없이도 충분 |
| 스케일링 근거 | backend는 **Redis 세션 덕에 stateless** → `replicas: 3` 그냥 됨 | M7 설계의 k8s 관점 재해석 |
| 함정 학습 | `tasks/expire.rs`가 replica마다 돎 → **CronJob 분리** | 실전 "싱글턴 작업" 문제 |
| 이미지 공급 | 로컬 이미지(OrbStack 공유, Phase 1 검증) → **Phase 8 로컬 레지스트리 `localhost:5050`** (맥 5000은 AirPlay 점유) | Jenkins push / kubelet pull 사슬 |
| 노출 | port-forward → Service(LB) → **Gateway API** 순 | frontend Pod nginx의 `/api` 프록시를 HTTPRoute로. ingress-nginx 은퇴(2026-03)로 Ingress 대신 Gateway API(SIG Network 권고) |
| 데이터 | MySQL **StatefulSet+PVC**, k8s에 **새 DB** (자동 마이그레이션), seed는 **Job** | 기존 `.data/mysql` 안 가져옴 |
| 설정/시크릿 | ConfigMap(비밀 아닌 것) / **Secret**(JWT_SECRET, DB pw) | impl2 평문 실수 재발 금지 |
| 매니페스트 | 순수 YAML → **Kustomize** (Helm 안 함) | 원시 개념 먼저 |
| CI/CD | **Jenkins = CI**(테스트·빌드·push·태그 갱신) / **Argo CD = CD**(GitOps 동기화) | 현재 업계 표준 분업 |
| CI 세부 (Phase 9) | 기존 `jenkins` 컨테이너 재사용, lineup3용 잡 신규. `ci/Jenkinsfile.*`. Test는 빌드마다 임시 mysql·redis 컨테이너. 태그 = git SHA. `sed`로 매니페스트 태그 갱신 → commit·push(토큰은 Jenkins credentials). `changeset`으로 루프 방지. Deploy/Smoke 스테이지 없음 | CI/CD 분업, 자기완결 테스트 |
| CD 세부 (Phase 9) | Argo CD `argocd` ns, UI port-forward. Application: `k8s/manifests`(recurse) → `linenb`, automated+selfHeal+prune. Secret 선주입 유지, seed Job은 Argo 밖 | GitOps 본연 |
| 태그 | 불변 태그(git SHA 또는 빌드번호). `latest` 안 씀 | k8s 안티패턴 회피 |
| 네임스페이스 | `linenb` 전용 | 격리·정리 |

## 아키텍처 (완성 시)

```
개발자 git push ─▶ GitHub(lineup3)
                      │
        ┌─────────────┴──────────────┐
        ▼ (CI)                       ▼ (CD, GitOps)
   Jenkins                       Argo CD (클러스터 상주)
   테스트→빌드→registry push       k8s/ 매니페스트 감시 → 동기화
   →k8s/ 태그 갱신 commit
                                     │
   ┌──── OrbStack Kubernetes · namespace linenb ────┐
   │  Gateway ──/────▶ frontend (Deployment ×2)      │
   │ (HTTPRoute)─/api─▶ backend  (Deployment ×3) ◀── Service 로드밸런싱
   │                      │                          │
   │                      ├─▶ mysql (StatefulSet+PVC) │
   │                      └─▶ redis (Deployment)      │
   │  CronJob: expire(72h 만료)   Job: seed           │
   └─────────────────────────────────────────────────┘
```

## Phase 체크리스트

- [x] **Phase 1** — 클러스터 준비: OrbStack k8s ON, kubectl, namespace `linenb`, **로컬 이미지 공유 검증** → [`phase-01-cluster.md`](phase-01-cluster.md)
- [x] **Phase 2** — Redis: 첫 Deployment + Service (Pod/Deployment/Service/DNS 개념) → [`phase-02-redis.md`](phase-02-redis.md)
- [x] **Phase 3** — MySQL: StatefulSet + PVC + **Secret** (seed Job은 Phase 4로) → [`phase-03-mysql.md`](phase-03-mysql.md)
- [x] **Phase 4** — Backend: Deployment + ConfigMap + **Secret** + readiness/liveness probe + seed **Job**(이미지 `7213ff1`, git SHA 태그) → [`phase-04-backend.md`](phase-04-backend.md)
- [x] **Phase 5** — 스케일링: `replicas: 3` + Service LB 확인 → expire 중복 발견 → **CronJob 분리** ★ (이미지 `b4336e3`) → [`phase-05-scaling.md`](phase-05-scaling.md)
- [x] **Phase 6** — Frontend: Deployment ×2 + **LoadBalancer** Service (이미지 `48d2e25`, nginx 업스트림 `backend`) → [`phase-06-frontend.md`](phase-06-frontend.md)
- [x] **Phase 7** — **Gateway API**(Envoy Gateway v1.9.1): `Gateway` + `HTTPRoute`(`/api`→backend, `/`→frontend), 요청 단위 LB 69:66:65, 롤링 재시작 341회 실패 0 → [`phase-07-gateway.md`](phase-07-gateway.md)
- [x] **Phase 8** — 레지스트리: 로컬 `registry:2`(`localhost:5050`), 매니페스트 4곳 `localhost:5050/…`, `Successfully pulled` 증명 → [`phase-08-registry.md`](phase-08-registry.md)
- [x] **Phase 9** — CI/CD: Jenkins(CI, `ci/Jenkinsfile.*`) + **Argo CD** v3.5.2(CD, `k8s/argocd/application.yaml`). push→새 Pod 7분, 수동 개입 0 → [`phase-09-cicd.md`](phase-09-cicd.md)
- [x] **Phase 10 (소형)** — Kustomize: `kustomization.yaml`(`images:`), Argo Kustomize 소스, Jenkins `sed`→`kustomize edit set image`. 오버레이는 안 함 → [`phase-10-kustomize.md`](phase-10-kustomize.md)
- [ ] **Phase 10.5 (선택)** — kind 멀티 노드: 같은 매니페스트 이식, Pod 분산(`podAntiAffinity`), `drain` 관찰
- [x] **Phase 11** — 회고 → [`phase-11-retro.md`](phase-11-retro.md) (목표 대비, 최종 아키텍처, Phase별 한 줄, 실수 통계, lineup2 대비, 열린 과제)

각 Phase는 `k8s/phase-NN-*.md` 노트 + 매니페스트로 남긴다. 디렉토리 규칙(Phase 1에서 확정):

```
k8s/
├── README.md · phase-NN-*.md   # 문서
├── experiments/                # 검증·실험용 YAML (Argo CD 경로 밖)
└── manifests/                  # ⬅ Argo CD가 감시할 경로. namespace.yaml + 컴포넌트별 하위 디렉토리
```

## 진행 방식

- 단계별로 하나씩. 사용자가 직접 실행·작성, Claude는 설명·안내. (CLAUDE.md §6)
- 실패는 막지 않고 겪은 뒤 원인을 짚는다.

## 열린 결정 (다음 Phase에서 확정)

| 발견 Phase | 결정할 Phase | 내용 |
|---|---|---|
| ~~1~~ | ~~6~~ | ~~frontend nginx `linenb-backend`~~ → 해결: nginx.conf를 `backend:8080`으로 수정(B), 이미지 `48d2e25` |
| ~~6~~ | ~~7~~ | ~~frontend LoadBalancer~~ → ClusterIP로 복귀, Gateway가 입구. `X-Forwarded-For`는 SNAT된 노드 IP(실제 클라이언트 IP는 필요 시) |
| ~~4~~ | ~~7~~ | ~~graceful shutdown~~ → 롤링 재시작 341회 실패 0. 수백 ms 요청·장기 연결이 생기면 `preStop.sleep` + axum graceful 재검토 |
| 7 | 11 | frontend nginx `/api` 프록시가 안 타는 경로가 됨 — 제거 여부 회고에서 |
| 6 | 10.5 | OrbStack k8s는 단일 노드 전용 → 멀티 노드는 kind/k3d로 선택 Phase |
| ~~1~~ | ~~3~~ | ~~PVC StorageClass~~ → 확인: `local-path (default)`, Reclaim Delete, WaitForFirstConsumer |
| ~~3~~ | ~~4~~ | ~~seed Job~~ → 완료: `k8s/jobs/seed-job.yaml`, 이미지 `linenb-backend:7213ff1` |
| 4 | 7 | backend에 graceful shutdown 없음 — 롤링 업데이트 시 옛 Pod가 `Error`로 종료, 진행 중 요청 끊김 가능 |
| ~~4~~ | ~~9~~ | ~~seed Job~~ → `k8s/jobs/` 유지(Argo 밖). sync hook 전환은 Phase 11 후보 |
| ~~3~~ | ~~9~~ | ~~Secret 선주입~~ → 확인: Argo는 git에 없는 Secret을 모름, `prune`에도 안전. 대안(Sealed/External Secrets)은 회고 |
| ~~9~~ | ~~10~~ | ~~sed → Kustomize~~ → 완료. dev/prod 오버레이·CI push 경쟁 시 rebase는 필요해지면 |
| 9 | 11 | seed Job → Argo sync hook · Argo UI를 Gateway로 · webhook |

## 진행 로그

| 날짜 | Phase | 내용 |
|---|---|---|
| 2026-09-0x | 0 | impl2에서 fork(lineup3). 무관 자산 제거(cicd/aws/docs/infra/히스토리). 설계 논의·확정(위 표). 로드맵 합의 |
| 2026-09-07 | 1 | OrbStack k8s ON(k3s 1.35.6, docker 런타임). kubectl 1.33→1.35.8(brew @1.35 alias). ns `linenb`. **로컬 이미지 공유 검증 성공**(`already present on machine`). 부수 발견: frontend 이미지 CrashLoop — nginx 업스트림 `linenb-backend` DNS 실패 → Phase 6 결정 |
| 2026-09-07 | 2 | Redis Deployment(1)+ClusterIP Service `redis`. DNS `redis.linenb.svc.cluster.local`→ClusterIP 확인, 일회용 Pod에서 `redis-cli -h redis ping` PONG. Pod 삭제→RS가 1초 내 재생성, EndpointSlice 자동 갱신 관찰. 실수: template 들여쓰기(→`unknown field spec.selector.template`) |
| 2026-09-07 | 3 | MySQL StatefulSet(`mysql-0`)+headless Service+PVC `data-mysql-0`(local-path). Secret `mysql-secret`(git 제외, example만 커밋). 접속·utf8mb4·**Pod 삭제 후 데이터 생존** 확인. base64≠암호화, last-applied 평문 잔존, compose `command`=k8s `args` 함정. seed Job → Phase 4 |
| 2026-09-08 | 4 | backend Deployment+Service `backend`, ConfigMap+Secret(`$(MYSQL_PASSWORD)` 조립로 중복 제거). **probe 유무 대비 실험**(MySQL 다운: Endpoint 유지 vs `ready=false`), 롤아웃 정지 안전장치 관찰. Dockerfile에 seed 추가 → **impl3 첫 이미지 `7213ff1`** → seed Job → 로그인 200. 실수: `BATABASE_URL`, `sqlx=wran` |
| 2026-09-08 | 5 | backend replicas 3. ConfigMap env 미반영 체험→`rollout restart`. 클러스터 내 curl로 LB 4:3:2·전부 200(Redis 세션). `sqlx::query=debug`로 **UPDATE 분당 3회** 확인(`logs -l`은 `--tail=10` 함정). 앱에 `run_once`+`EXPIRE_TASK`+`--bin expire`(TDD, 70 tests) → CronJob `expire` 매분 1회, backend UPDATE 0. 이미지 `b4336e3` |
| 2026-09-09 | 6 | nginx 업스트림 `linenb-backend`→`backend`(B) → frontend 이미지 `48d2e25`. Deployment ×2 + **LoadBalancer** Service(EXTERNAL-IP = 노드 IP `192.168.139.2`, NodePort 30245). 맥 브라우저로 로그인·목록·상세 전 경로 200. 분배 단위 = 연결(keep-alive), SNAT 관찰. 멀티 노드 질문 → 선택 Phase 10.5 |
| 2026-09-09 | 7 | ingress-nginx 은퇴 확인 → **Gateway API + Envoy Gateway**로 결정 변경. frontend → ClusterIP. CRD+컨트롤러 `--server-side` 설치. GatewayClass(오타→침묵→immutable→재생성)·Gateway → Envoy Pod+LB 자동 생성. HTTPRoute ×2. Envoy가 backend Pod IP로 **요청 단위** 균등 분배, nginx `/api` 0. 롤링 재시작 341회 실패 0 |
| 2026-09-09 | 8 | `registry:2` 컨테이너(`localhost:5050`, 볼륨). backend `b4336e3`·frontend `48d2e25` tag+push. 매니페스트 4곳 → `localhost:5050/…`. **로컬 이름표 제거 후 apply → `Successfully pulled`** (81ms/68ms). 태그 가변·digest 불변 |
| 2026-09-10~11 | 9 | Argo CD v3.5.2 설치, Application(automated+selfHeal+prune) → 15리소스 인수. private repo → PAT read-only Secret. selfHeal 즉시 복구. Jenkins 잡 2개 + `ci/Jenkinsfile.*`(임시 컨테이너 테스트, SHA push, sed commit). **push→새 Pod 7분 무개입.** frontend 동일. 실수 다수(오타·`&`·read-only 토큰) |
| 2026-09-11 | 10 | `kustomization.yaml`(15 resources + images newTag) → `kubectl diff -k` spec 동일. Argo `directory` 제거→Kustomize 자동 감지. Jenkins `sed`→`kustomize edit set image`(컨테이너). 두 잡 순차 commit → Pod `c06a1f6`/`df89819`. 실수: `//` in sh, 이미지 경로 |
| 2026-09-11 | 11 | 회고. **실습 완료** — 남은 선택: 10.5 멀티 노드 |
| 2026-09-15 | 휴면 | kind 실습(별도 샘플 repo)을 위해 **OrbStack k8s OFF**. `orb config set k8s.enable false` → `orb stop && orb start` 필요(CLI는 재시작 시 반영). `jenkins`·`registry` `docker stop`, registry restart 정책 `always`→`unless-stopped`. 볼륨·PVC·k3s 상태 보존. 복구는 아래 §휴면·복구 |


## 휴면·복구 (2026-09-15 ~)

kind 실습 동안 lineup3 클러스터는 **꺼 둔 상태**. Pod를 지운 게 아니라 k3s 자체를 내렸다 — Argo `selfHeal`이 `scale 0`을 되돌리므로 클러스터 안에서 내리는 건 무의미하고, 선언형 리소스는 k3s가 다시 뜨면 컨트롤러가 알아서 재생성한다.

| 대상 | 휴면 방법 | 상태 보존 위치 |
|---|---|---|
| k3s(linenb·argocd·envoy-gateway·kube-system) | `orb config set k8s.enable false` → `orb stop && orb start` | k3s 데이터 + PVC `data-mysql-0`(local-path). **설정 화면의 Reset은 절대 누르지 말 것**(PVC 포함 전부 삭제) |
| `jenkins`(8090/50000) | `docker stop jenkins` | 볼륨 `jenkins_home` |
| `registry`(5050) | `docker stop registry` + `docker update --restart=unless-stopped registry` | 볼륨 `registry-data` |

Jenkins까지 세운 이유: pollSCM 2분이라 살려두면 kind 실습 중 lineup3 push에 빌드·레지스트리 push·매니페스트 commit이 클러스터 없이도 일어난다.

**복구 순서**

```bash
orb config set k8s.enable true && orb stop && orb start
kubectl config use-context orbstack        # kind가 current-context를 kind-<이름>으로 바꿔 놓음
kubectl get nodes                          # Ready 대기
kubectl get pods -A                        # mysql → backend probe 통과까지 1~2분
kubectl get application -n argocd          # Synced / Healthy
kubectl get gateway -n linenb              # ADDRESS(192.168.139.2) 바뀌었는지 확인
docker start registry jenkins
git pull --ff-only                         # 태그의 진실은 kustomization.yaml — 작업 전 동기화
```

kind와 겹치는 지점은 kubeconfig 컨텍스트뿐. kind 노드는 일반 Docker 컨테이너(`<이름>-control-plane`)라 `kind delete cluster`로 정리되고, kind 로컬 레지스트리 예제 포트(5001)는 5050·8090과 충돌하지 않는다.

# 모니터링 ====
watch -d 'kubectl get pods,deploy,svc; echo; echo "── envoy-gateway-system ──"; kubectl get pods,svc -n envoy-gateway-system; echo; echo "── Gateway API ──"; kubectl get gatewayclass,gateway,httproute'
