# Phase 1 — 클러스터 준비 (2026-09-07)

OrbStack 내장 Kubernetes를 켜고, kubectl로 접속하고, `linenb` namespace를 만들고,
**로컬 Docker 이미지가 push 없이 Pod에서 쓰이는지** 검증했다.

## 결과 요약

| 항목 | 결과 |
|---|---|
| 클러스터 | OrbStack 2.2.3 내장 **k3s** v1.35.6+orb1, 단일 노드 `orbstack`(control-plane + worker), arm64 |
| 컨테이너 런타임 | **`docker://29.4.0`** → Docker 이미지 저장소를 kubelet이 그대로 사용 |
| kubectl | OrbStack 번들 1.33.9(skew −2 경고) → brew `kubernetes-cli@1.35` 1.35.8로 교체(alias) |
| namespace | `linenb` 생성(`k8s/manifests/namespace.yaml`), context 기본 namespace로 설정 |
| 로컬 이미지 공유 | **검증 성공** — Events에 `Container image "linenb-frontend:9" already present on machine` |
| 부수 발견 | frontend 이미지가 k8s에서 CrashLoopBackOff — nginx 업스트림 `linenb-backend` DNS 실패 (Phase 6 결정 사항) |

## 1-1. Kubernetes ON · context

- OrbStack Settings → Kubernetes → Enable (CLI: `orb start k8s`)
- OrbStack이 `~/.kube/config`를 만들고 context `orbstack`을 등록한다. 켜기 전엔 파일 자체가 없었다.
- `kubectl config current-context` → `orbstack`, `kubectl get nodes` → `Ready control-plane`

**kubectl 버전 skew.** `/usr/local/bin/kubectl`은 OrbStack 앱 안의 1.33.9 심볼릭 링크였고 서버는 1.35.6.
공식 지원 범위는 ±1 마이너. brew 기본 `kubernetes-cli`는 1.37(+2)라 역시 경고 → 버전 지정 formula 사용.

```bash
brew install kubernetes-cli@1.35
echo 'alias kubectl=/opt/homebrew/opt/kubernetes-cli@1.35/bin/kubectl' >> ~/.zshrc
```

- keg-only라 `/opt/homebrew/bin`에 링크되지 않음 → `opt/` 경로를 alias로 지정
- 이 맥북은 PATH에서 `/usr/local/bin`이 `/opt/homebrew/bin`보다 앞이라, PATH 순서에 기대면 안 됨
- alias는 대화형 셸에만 적용. Claude의 Bash 도구는 여전히 OrbStack 1.33을 씀(확인 용도라 무방)

## 1-2. 노드·시스템 pod 관찰

`kubectl get pods -A` → `kube-system`에 **coredns, local-path-provisioner** 둘뿐.

| 구성요소 | kubeadm | k3s (OrbStack) |
|---|---|---|
| api-server · scheduler · controller-manager | static pod | k3s 단일 프로세스에 내장 (pod 아님) |
| etcd | pod | 내장 sqlite(kine) |
| kube-proxy | DaemonSet | 내장 (`Kube-Proxy Version:` 빈 칸) |
| CNI | 별도 설치 | flannel 내장 (`host-gw`) |
| DNS | coredns | coredns pod |
| 스토리지 프로비저너 | 없음 | **local-path-provisioner** pod → Phase 3 PVC가 이걸 씀 |

`kubectl describe node orbstack`에서 본 것:

- Conditions 모두 정상(Ready True, *Pressure False). **Taints: none** → 앱 pod가 이 노드에 배치됨
  (kubeadm이면 control-plane에 `NoSchedule` taint)
- Allocatable: CPU 14, 메모리 ≈15.7GiB, pod 110, PodCIDR `192.168.194.0/25`(≈126 IP)
- 현재 requests: coredns 100m/70Mi 뿐. requests = 스케줄러 예약량, limits = 상한 (Phase 4에서 직접 작성)
- 노드 IP `192.168.139.2` (OrbStack VM)

## 1-3. namespace `linenb` — 첫 매니페스트

`kubectl create ns`는 클러스터에만 남는다. Phase 9 Argo CD가 **git의 YAML**을 보고 동기화하므로
모든 리소스를 파일로 남긴다. 문서와 매니페스트를 분리:

```
k8s/
├── README.md · phase-NN-*.md      # 문서
├── experiments/                    # 검증용 (Argo CD 경로 밖)
└── manifests/                      # ⬅ Argo CD가 감시할 경로
    └── namespace.yaml
```

```bash
kubectl apply -f k8s/manifests/namespace.yaml      # 두 번 실행하면 unchanged (멱등)
kubectl config set-context --current --namespace=linenb
```

## 1-4. 로컬 이미지 공유 검증 — `k8s/experiments/local-image-pod.yaml`

맨 Pod로 `linenb-frontend:9`를 `imagePullPolicy: Never`로 띄웠다. `Never`를 고른 이유: 성공하면 로컬 사용 증명,
없으면 pull 시도 없이 `ErrImageNeverPull`로 즉시 실패 → 결과가 모호하지 않다.

| imagePullPolicy | 동작 | 기본값 조건 |
|---|---|---|
| `Always` | 매번 레지스트리 확인 | 태그 `latest` 또는 태그 생략 |
| `IfNotPresent` | 로컬 있으면 사용, 없으면 pull | 그 외 태그 |
| `Never` | 로컬만, 없으면 즉시 실패 | 명시해야 함 |

→ README의 "`latest` 안 씀" 결정의 근거이기도 하다.

**결과: 이미지는 찾았으나 컨테이너가 죽었다.**

```
Normal   Pulled    Container image "linenb-frontend:9" already present on machine   ← 검증 성공
Normal   Created / Started (x4)
Warning  BackOff   Back-off restarting failed container                              ← 앱 문제
```

`kubectl logs local-image-test`:

```
nginx: [emerg] host not found in upstream "linenb-backend" in /etc/nginx/conf.d/default.conf:9
```

`frontend/nginx.conf`가 `/api/`를 `http://linenb-backend:8080`으로 프록시하는데, nginx는 **시작 시** 업스트림
호스트명을 DNS로 풀고 실패하면 종료한다. impl2에선 Docker 내장 DNS가 컨테이너 이름을 풀어 줬지만,
k8s `linenb` namespace엔 그 이름의 Service가 없어 coredns가 NXDOMAIN.

```
impl2:  nginx ─"linenb-backend"─▶ Docker DNS ─▶ 컨테이너 IP   ✔
impl3:  nginx ─"linenb-backend"─▶ coredns ─▶ Service 없음     ✘ → [emerg] 종료
```

### 배운 것: 실패의 층을 구분한다

| 증상 | 층 | 진단 도구 |
|---|---|---|
| `ErrImageNeverPull` / `ImagePullBackOff` | 이미지 공급 | `describe pod` Events |
| `CrashLoopBackOff` (Started 후 BackOff) | 컨테이너 안의 프로세스 | **`kubectl logs`** (`--previous`) |

`restartPolicy: Always`(Pod 기본값) → kubelet이 재시작하되 대기를 두 배씩 늘림(10s→20s→40s… 최대 5m).
`RESTARTS` 열이 누적 횟수.

## 다음 Phase로 넘기는 결정

- **Phase 6 (frontend)**: backend Service 이름을 `linenb-backend`로 지어 **이미지 무수정**으로 쓸지,
  Phase 7 Ingress가 `/api`를 맡게 하고 nginx 프록시를 걷어낼지. (nginx.conf는 시작 시 DNS 필수라
  frontend Pod가 backend Service보다 먼저 뜨면 죽는다 — 기동 순서 의존성도 함께 고려)
- **Phase 3**: PVC의 StorageClass가 `local-path`(k3s 기본)인지 `kubectl get storageclass`로 확인

## 명령어 모음

```bash
orb start k8s
kubectl config current-context ; kubectl get nodes
kubectl get pods -A ; kubectl describe node orbstack
kubectl apply -f k8s/manifests/namespace.yaml ; kubectl get ns
kubectl config set-context --current --namespace=linenb
kubectl apply -f k8s/experiments/local-image-pod.yaml ; kubectl get pod local-image-test -w
kubectl describe pod local-image-test | sed -n '/^Events:/,$p'
kubectl logs local-image-test [--previous]
kubectl delete -f k8s/experiments/local-image-pod.yaml
```
