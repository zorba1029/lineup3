# Phase 11 — 회고 (2026-09-11)

2026-09-04 fork → 09-11 완료. 32 커밋(그중 5개는 Jenkins가 commit), Phase 노트 10개, 매니페스트 16파일, 레지스트리 태그 backend 5 · frontend 5.
`linenb` namespace Pod 7개(backend 3 · frontend 2 · mysql · redis) + 매분 CronJob, 클러스터 전체 22 Pod(Argo CD 7, Envoy 2, k3s 2 …).

## 1. 목표 대비

| README 목표 | 결과 |
|---|---|
| 앱 소스 그대로, 배포·운영만 k8s로 | 앱 코드 변경은 둘뿐 — `run_once`+`EXPIRE_TASK`(Phase 5, k8s 때문에 필요), 기동 로그 version 필드(Phase 9 e2e 실험용). 둘 다 로컬 `cargo run`엔 무영향 |
| k8s 핵심 개념을 워크로드별로 | Deployment(redis·backend·frontend) · StatefulSet+PVC(mysql) · ConfigMap/Secret · Job(seed)/CronJob(expire) · probe · 롤링 업데이트 · Service 3타입 · Gateway API |
| backend replicas + Service LB, expire 중복 → CronJob | replicas 3 → kube-proxy 연결 단위 4:3:2 → **UPDATE 분당 3회 발견** → CronJob 분리 → 0. Phase 7에서 Envoy가 **요청 단위** 69:66:65 |
| GitOps CI/CD: Jenkins + Argo CD | push → 7분 뒤 새 Pod, 수동 개입 0. Kustomize `newTag`가 태그의 진실 |

처음 질문했던 "브라우저 → SPA → 백엔드 인스턴스 여러 개 → LB가 하나로": 브라우저는 `192.168.139.2`(Gateway) 하나만 알고,
Envoy가 `/api`를 backend Pod IP 셋에 요청마다 돌린다. Service는 그 자체가 LB이고, Gateway는 그 앞의 L7 입구다.

## 2. 최종 아키텍처

```
개발자 git push (backend/** · frontend/**)
   │  pollSCM 2분
   ▼
Jenkins(기존 컨테이너, DooD)  lineup3-backend · lineup3-frontend
   Test(임시 mysql·redis) → Build → push localhost:5050/…:<SHA> → kustomize edit set image → commit·push main
   │  Argo poll 3분
   ▼
Argo CD (argocd ns) ── Application linenb: k8s/manifests (Kustomize) ── automated · selfHeal · prune
   │
   ▼  OrbStack k3s · namespace linenb
   Gateway linenb (Envoy, 192.168.139.2:80)
     ├─ HTTPRoute /api ─▶ Service backend ─▶ backend ×3 (probe /readyz·/healthz, EXPIRE_TASK=false)
     │                                          ├─▶ Service mysql(headless) ─▶ mysql-0 (StatefulSet, PVC local-path)
     │                                          └─▶ Service redis ─▶ redis ×1 (세션, TTL)
     └─ HTTPRoute /    ─▶ Service frontend ─▶ frontend ×2 (nginx, 정적)
   CronJob expire (매분, Forbid)      Job seed (k8s/jobs/, 수동)
   Secret: mysql-secret · backend-secret (git 밖, 선주입)   registry:2 (localhost:5050, 클러스터 밖)
```

## 3. Phase별 한 줄

| Phase | 핵심 한 줄 | 잊지 말 것 |
|---|---|---|
| 1 | OrbStack = k3s 단일 노드, 런타임 docker → 로컬 이미지 공유 | `ErrImageNeverPull`(이미지)과 `CrashLoopBackOff`(프로세스)는 다른 층. `logs`로 |
| 2 | Deployment→RS→Pod, label로 연결, Service=고정 IP+DNS | `pod-template-hash`, resolv.conf `search`, `kubectl logs -l`은 `--tail=10` |
| 3 | StatefulSet은 이름·디스크 유지. Secret은 base64(≠암호화), git 밖 | `command`=ENTRYPOINT/`args`=CMD, `last-applied`에 평문, example은 `.yaml.example` |
| 4 | env 3방식(`$(VAR)` 조립), probe 유무 대비, 롤아웃은 새 Pod Ready 전엔 옛 Pod 유지 | liveness에 의존성 체크 금지. 앱 필수 env 오타는 로그 한 줄 |
| 5 | replicas는 template을 안 바꿈(env 미반영), 배경 작업은 replica마다 → CronJob | `rollout restart`, `concurrencyPolicy: Forbid`, 멱등이라 조용한 함정 |
| 6 | Service 타입은 포함 관계, LB 분배 단위는 연결 | OrbStack EXTERNAL-IP = 노드 IP, SNAT |
| 7 | ingress-nginx 은퇴 → Gateway API. GatewayClass/Gateway/HTTPRoute 역할 분리 | `controllerName` 불일치는 침묵, immutable. Envoy는 요청 단위·Pod IP 직접 |
| 8 | 레지스트리는 클러스터 밖. 태그 가변·digest 불변 | 맥 5000은 AirPlay. `docker rmi`로 이름표 떼고 pull 증명 |
| 9 | Jenkins·Argo는 GitHub만 본다. Argo는 3-way 비교, selfHeal은 즉시 | private repo 자격증명, 토큰 2개(최소 권한), `parameters`는 한 번 파싱 후, `HEAD:main` |
| 10 | `kustomization.yaml` `images.newTag`가 태그의 진실 | `kubectl apply -k` 금지(tracking 훼손), sh 안 `//`는 주석 아님 |

## 4. 실수 유형 통계 (노트에 기록된 것 기준)

| 유형 | 건수 | 예 | 방지책 |
|---|---|---|---|
| 오타 (YAML 키·이미지·URL·플래그) | ~15 | `BATABASE_URL`, `gatewat`, `restartPlicy`, `dpipeline`, `reployment`, `kustomize:v5.7.1` | API 서버·kustomize·Groovy가 경로를 짚어 줌. 에러의 **경로**를 읽는다 |
| 저장 전 apply / push 전 빌드 | 5 | `unchanged`인데 바뀐 줄 알았음, Jenkins가 옛 파일 | `configured`를 확인. Jenkins·Argo는 GitHub만 본다 |
| 셸 문법 | 4 | `&` 하나, `-- tail=5`, `$(REGISTRY}`, `//` 주석 | 띄어쓰기·괄호 종류 |
| 도구 기본값 함정 | 4 | `logs -l` tail 10, `parameters` 첫 파싱, `H/2` 오프셋, 5000 포트 | 노트에 남김 |
| 권한 | 1 | read-only 토큰으로 push | 역할별 토큰 |
| 예측이 틀린 것 (Claude) | 2 | Argo 첫 sync에 롤링 예상(3-way라 아님), brew 경로가 PATH 앞(아님) | 검증 후 정정을 노트에 |

실수는 전부 즉시 드러났고(스키마 검증, 컴파일 에러, 로그 한 줄), 조용히 넘어간 건 `sqlx=wran` 하나(기본값과 결과가 같아서)뿐이었다.

## 5. lineup2(Docker/Jenkins) 대비

| | lineup2 | lineup3 |
|---|---|---|
| 실행 | Jenkins가 `docker run` | Argo CD가 git과 클러스터를 맞춤. Jenkins는 이미지·태그까지 |
| 인스턴스 | 컨테이너 1개 | backend 3·frontend 2, Service/Envoy 분배 |
| 설정·비밀 | `-e JWT_SECRET=…` 평문 | ConfigMap / Secret(git 밖) |
| 입구 | nginx 컨테이너 프록시 | Gateway API(Envoy). frontend nginx 프록시는 안 타는 경로 |
| 데이터 | `.data/mysql` 바인드 | StatefulSet + PVC |
| 배경 작업 | 프로세스 안 타이머 | CronJob (replica 무관) |
| 배포 검증 | Smoke 스테이지 | probe + Argo Health |
| 그대로인 것 | Jenkins 컨테이너·DooD·pollSCM·changeset, 앱 코드·테스트, 데모 계정 | |

## 6. 열린 과제

| 과제 | 언제 |
|---|---|
| **멀티 노드**(kind/minikube): Pod 분산, `podAntiAffinity`, `drain`, local-path 한계 체감 | 선택 Phase 10.5 |
| Secret 선주입의 대안: Sealed Secrets / External Secrets / SOPS | 클러스터를 새로 만들 때 |
| seed Job → Argo sync hook(`PostSync`) | 필요 시 |
| graceful shutdown(`preStop.sleep` + axum) | 수백 ms 요청·장기 연결이 생기면 |
| Argo UI를 Gateway HTTPRoute로(호스트명·TLS), webhook으로 poll 대기 제거 | 편의 |
| Kustomize 오버레이(dev/prod), CI push 경쟁 시 rebase | 환경이 둘 이상이 되면 |
| frontend nginx `/api` 프록시 제거 여부 | 로컬 docker 실행을 포기할 때 |
| 레지스트리 GC, 오래된 태그 정리 | 태그가 수십 개 되면 |

## 7. 한 문장

k8s의 가치는 "컨테이너를 띄우는 것"이 아니라 **"원하는 상태를 선언하면 누군가 계속 맞춰 준다"** 는 조정 루프에 있고,
그 루프가 RS(Pod 수) → Deployment(RS 정의) → Argo CD(git) 순으로 겹겹이 쌓인다는 걸 손으로 확인한 실습이었다.
