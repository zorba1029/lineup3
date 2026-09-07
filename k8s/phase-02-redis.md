# Phase 2 — Redis: 첫 Deployment + Service (2026-09-07)

Redis를 Deployment(replicas 1)와 ClusterIP Service로 올리고, 다른 Pod에서 DNS 이름 `redis`로 접속되는 것과
Pod를 죽였을 때 ReplicaSet이 되살리며 Service가 새 Pod를 자동으로 따라가는 것을 확인했다.

## 결과 요약

| 항목 | 결과 |
|---|---|
| 매니페스트 | `k8s/manifests/redis/deployment.yaml`, `k8s/manifests/redis/service.yaml` |
| 워크로드 | Deployment `redis` → RS `redis-748cffd85d` → Pod `redis-748cffd85d-xxxxx` (이미지 `redis:7-alpine`, 로컬) |
| Service | `redis` ClusterIP `192.168.194.222:6379` → EndpointSlice가 Pod IP 추적 |
| DNS | `redis` → `redis.linenb.svc.cluster.local` → ClusterIP (coredns `192.168.194.138`) |
| 검증 | `exec redis-cli ping` PONG · 일회용 Pod에서 `redis-cli -h redis ping` PONG · Pod 삭제 후 1초 내 재생성, Endpoint 자동 갱신 |
| 대역 | Pod `192.168.194.0/25` · Service `192.168.194.128/25`(추정) — k3s 기본 `10.42/10.43`이 아니라 OrbStack 설정값 |

## 설계 결정: Redis는 왜 Deployment인가

PLAN2대로 Redis는 세션·denylist만 담고 AOF 없이 TTL로 자멸한다. Redis 재시작 = 전원 재로그인일 뿐 도메인 데이터는
무사하다. 디스크도 고정 이름도 필요 없으니 Deployment로 충분. MySQL은 반대 → Phase 3 StatefulSet+PVC.

| docker-compose `redis:` | k8s |
|---|---|
| `image: redis:7-alpine` | Deployment의 Pod template |
| `container_name: linenb-redis` | 없음. Pod 이름은 자동 생성, **label**로 식별 |
| `ports: "6379:6379"` | 불필요. 내부 통신은 Service |
| `healthcheck: redis-cli ping` | readinessProbe (Phase 4에서 추가) |

## 2-1. Deployment

```
Deployment(redis)  ──관리──▶  ReplicaSet(redis-748cffd85d)  ──관리──▶  Pod(redis-748cffd85d-scr6j)
"template + replicas 선언"     "template 해시별 1개, N개 유지"        "실제 컨테이너"
```

| 필드 | 의미 |
|---|---|
| `apiVersion: apps/v1` | Deployment는 `apps` 그룹 (Namespace/Pod/Service는 core `v1`) |
| `spec.replicas` | 유지할 Pod 수 |
| `spec.selector.matchLabels` | 관리 대상 Pod의 label. **생성 후 변경 불가** |
| `spec.template` | Pod 설계도. Phase 1 Pod YAML에서 `apiVersion/kind/name` 뺀 구조 |
| `template.metadata.labels` | Pod에 붙는 label. selector와 불일치 시 apply 거부 |
| `imagePullPolicy` 생략 | 태그가 `latest`가 아니므로 `IfNotPresent` → 로컬 이미지 |
| `ports[].name: redis` | Service `targetPort`가 이름으로 참조 |

**자동 label `pod-template-hash=748cffd85d`**: Deployment가 template을 해시해 RS와 Pod에 붙임. template이 바뀌면
해시가 바뀌어 새 RS가 생기고 Deployment가 새 RS↑/옛 RS↓ = 롤링 업데이트. RS selector에 해시가 포함되어 옛 RS가
새 Pod를 자기 것으로 오인하지 않는다. (Phase 7에서 관찰)

**겪은 실수**: `template:`을 4칸 들여쓰기해 `selector`의 자식으로 만듦 →
`strict decoding error: unknown field "spec.selector.template"`. API 서버가 스키마 검증으로 **정확한 경로**를
알려 주므로, 경로의 부모(`selector`)를 보면 어디로 잘못 들어갔는지 바로 보인다.
`replicas`·`selector`·`template`은 `spec`의 형제 = 같은 들여쓰기.

## 2-2. Service

Pod IP는 재생성 시 바뀐다(`.5 → .9`). Service는 label로 Pod를 찾아 **고정 ClusterIP + DNS 이름**을 앞에 세운다.

```
"redis" ──▶ coredns ──▶ ClusterIP 192.168.194.222 ──▶ kube-proxy 규칙 ──▶ Pod 192.168.194.x:6379
             (고정)                                                       (가변, label로 추적)
```

| 필드 | 의미 |
|---|---|
| `metadata.name: redis` | **= DNS 이름**. backend `REDIS_URL=redis://redis:6379` |
| `spec.type` 생략 | `ClusterIP` (클러스터 내부 전용). 외부 노출은 NodePort/LoadBalancer/Ingress |
| `spec.selector` | `app: redis`. Deployment와 달리 `matchLabels` 키 없음 |
| `ports[].port` | Service가 여는 포트 |
| `ports[].targetPort: redis` | 컨테이너 포트를 **이름**으로 참조 → 컨테이너 포트가 바뀌어도 Service 무수정 |

### DNS 이름 세 형태와 search 목록

Pod의 `/etc/resolv.conf`: `search linenb.svc.cluster.local svc.cluster.local cluster.local`, `ndots:5`.

| 형태 | 언제 |
|---|---|
| `redis` | 같은 namespace |
| `redis.linenb` | 다른 namespace에서 |
| `redis.linenb.svc.cluster.local` | FQDN |

`nslookup redis`(busybox) 출력에 `redis.svc.cluster.local`·`redis.cluster.local` NXDOMAIN이 함께 찍히고 종료 코드가
0이 아니었던 것은 busybox nslookup이 **search 후보를 전부 질의해 모두 출력**하기 때문. glibc/Rust 리졸버는 첫 성공에서
멈춘다. 정상.

## 2-3. 검증

```bash
kubectl exec deploy/redis -- redis-cli ping                                   # PONG (Pod 안)
kubectl run redis-client --rm -it --restart=Never --image=redis:7-alpine -- redis-cli -h redis ping   # PONG (DNS 경유)
kubectl run dns-test     --rm -it --restart=Never --image=redis:7-alpine -- nslookup redis
```

`kubectl run --rm -it --restart=Never IMAGE -- CMD` = 일회용 Pod 관용구. 실제 리소스는 항상 YAML.

### 자가 치유 (Pod 삭제)

```bash
kubectl get pods -o wide -w            # 터미널 1
kubectl delete pod -l app=redis        # 터미널 2 (label로 삭제)
```

| 순간 | 상태 | 주체 |
|---|---|---|
| `scr6j Terminating` | SIGTERM, 종료 대기 | kubelet |
| `mkxd9 Pending` (NODE 없음) | 옛 Pod가 살아 있는데 새 Pod 생성 — 삭제 타임스탬프 시점에 RS가 "1개 부족" 판단 | replicaset-controller |
| `mkxd9 Pending` (NODE orbstack) | 노드 배정 | scheduler |
| `ContainerCreating → Running` (1s) | 로컬 이미지라 즉시 | kubelet |
| `scr6j Completed` | redis가 SIGTERM에 exit 0 (비정상이면 `Error`) | |

- 새 Pod: 같은 RS 접두어, IP `.5 → .9`. EndpointSlice가 `.9`로 자동 갱신 — Service 무수정
- RS Events `SuccessfulCreate` ×2 (from `replicaset-controller`). 되살린 주체는 Deployment가 아니라 **ReplicaSet**
- RS 어노테이션 `deployment.kubernetes.io/max-replicas: 2` = 롤링 업데이트 시 일시 2개 허용 (Phase 7)
- **약 1초 접속 불가 + 세션 전부 소실.** PLAN2 "TTL 자멸, 잃어도 재로그인"의 대가. MySQL엔 허용 불가 → Phase 3

## 명령어 모음

```bash
kubectl apply -f k8s/manifests/redis/deployment.yaml ; kubectl get deploy,rs,pods -o wide ; kubectl get pods --show-labels
kubectl apply -f k8s/manifests/redis/service.yaml ; kubectl get svc -o wide ; kubectl get endpointslices
kubectl exec deploy/redis -- redis-cli ping
kubectl exec deploy/redis -- cat /etc/resolv.conf
kubectl run redis-client --rm -it --restart=Never --image=redis:7-alpine -- redis-cli -h redis ping
kubectl delete pod -l app=redis ; kubectl get pods -o wide -w
kubectl describe rs -l app=redis | sed -n '/^Events:/,$p'      # -n 없으면 전체 + 범위가 중복 출력됨
```
