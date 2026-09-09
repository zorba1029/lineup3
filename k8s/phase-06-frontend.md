# Phase 6 — Frontend: Deployment ×2 + LoadBalancer Service (2026-09-09)

Phase 1의 열린 결정(nginx 업스트림 `linenb-backend`)을 **nginx.conf 수정(B)** 으로 풀고, impl3 첫 frontend 이미지
`linenb-frontend:48d2e25`를 Deployment ×2로 올렸다. Service를 `type: LoadBalancer`로 만들어 port-forward 없이
**맥의 브라우저 → 외부 IP → nginx → backend Service → backend ×3** 전 경로로 로그인·목록·상세까지 확인했다.

## 결과 요약

| 항목 | 결과 |
|---|---|
| 결정 | B. `proxy_pass http://backend:8080` (Service 이름 일관: redis·mysql·backend·frontend) |
| 이미지 | `linenb-frontend:48d2e25` (커밋 `48d2e25`, API base `/api/v1` 유지) |
| 매니페스트 | `k8s/manifests/frontend/{deployment,service}.yaml` |
| 워크로드 | Deployment `frontend` replicas 2, probe `/` (readiness·liveness 동일) |
| Service | **`type: LoadBalancer`** → ClusterIP `192.168.194.233` · NodePort `30245` · EXTERNAL-IP **`192.168.139.2`**(= 노드 IP) |
| 검증 | curl: LB·NodePort 둘 다 200, `/api/v1/auth/login` 200 · Safari: 로그인 → `/me` → `/requests`(5초 폴링) → `/requests/6` 전부 200, 두 Pod 모두 트래픽 수신 |
| 부수 확인 | Phase 1에서 CrashLoop이던 frontend 이미지가 **2초 만에 1/1** — `backend`가 ClusterIP로 풀리므로 |

## 6-0. 결정 — nginx가 `linenb-backend`를 찾는 문제

| 선택지 | 방법 | 장점 | 단점 |
|---|---|---|---|
| A | Service `linenb-backend` 추가 (`app: backend`) | 이미지 무수정 | Docker 시절 이름 박제, Service 중복 |
| **B (채택)** | `nginx.conf` → `backend:8080`, 재빌드 | 이름 일관, Ingress 전에 단독 검증 가능, 어차피 impl3 이미지 필요 | 재빌드 |
| C | 프록시 제거, Ingress가 `/api` 직접 | k8s 방식에 충실 | Phase 7 전엔 API 불가, 로컬 docker 실행도 깨짐 |

nginx는 시작 시 **Service 객체**만 있으면 됨(ClusterIP로 풀림). Pod 준비 여부는 무관 → Phase 1식 CrashLoop 없음.
Phase 7에서 Ingress가 `/api`를 backend로 직접 보내면 nginx 프록시는 안 타는 경로가 되지만, 무해하고 port-forward 검증엔 계속 쓸모.

`frontend/.env*`의 `VITE_API_URL`은 코드가 읽는 `VITE_API_BASE`와 이름이 달라 무시되는 impl1 잔재 (영향 없음).

## 6-1. 이미지

```bash
git commit -m "frontend: nginx /api 업스트림을 k8s Service 이름 backend로"   # 48d2e25
docker build -t linenb-frontend:$(git rev-parse --short HEAD) frontend/
docker run --rm linenb-frontend:48d2e25 sh -c 'grep proxy_pass /etc/nginx/conf.d/default.conf'
```

## 6-2. Deployment ×2 + LoadBalancer Service

- probe가 둘 다 `/`: nginx는 의존성이 없어 "index.html 200" 하나로 충분. **`/api`를 probe에 넣지 않음** — backend 장애 때
  frontend까지 Endpoint에서 빠지면 안 되므로
- env·envFrom 없음 (정적 서버)

### Service 타입은 층층이 포함 관계

| type | 접근 | 어떻게 |
|---|---|---|
| `ClusterIP` | 클러스터 안 | 가상 IP + DNS |
| `NodePort` | 노드 IP:30000~32767 | ClusterIP + 모든 노드에 포트 |
| `LoadBalancer` | 외부 IP | NodePort + **외부 LB에 IP 요청** — 누가 만드는지는 환경이 정함. 구현체 없으면 `<pending>` |

`kubectl get svc frontend` 한 줄에 세 층이 다 보인다: `LoadBalancer 192.168.194.233 192.168.139.2 80:30245/TCP`.
OrbStack은 EXTERNAL-IP로 **노드 IP 자체**를 내준다(클라우드면 별도 LB의 공인 IP).

## 6-3. 검증 — 맥에서 외부 IP로

```bash
curl -sI http://192.168.139.2/ | head -1 ; curl -sI http://192.168.139.2:30245/ | head -1     # 둘 다 200
curl -s -X POST http://192.168.139.2/api/v1/auth/login -H 'Content-Type: application/json' -d '{"username":"hong","password":"1234"}'   # 200
kubectl logs -l app=frontend --prefix -f | grep -v kube-probe     # 브라우저로 http://192.168.139.2 로그인·목록·상세
```

### nginx 접근 로그에서 배운 것

| 관찰 | 의미 |
|---|---|
| 브라우저 요청이 한 Pod(`l5942`)로 몰림 | **kube-proxy 분배 단위 = 연결.** keep-alive 연결이 살아 있는 동안 같은 Pod. Phase 5 curl은 매번 새 연결이라 흩어졌음. Safari의 별도 네트워킹 프로세스(`apple-touch-icon`)는 다른 연결 → `d7q4g` |
| 출발지 IP `192.168.194.1` | LB를 거치며 SNAT (`externalTrafficPolicy: Cluster` 기본). 실제 클라이언트 IP는 `Local` 또는 Ingress `X-Forwarded-For` (Phase 7) |
| `kube-probe/1.35` 5초마다 | readiness·liveness ×2 Pod. `grep -v kube-probe`로 걸러서 본다 |
| 첫 `POST /auth/refresh` 401 → `/login` | refresh 쿠키 없음. PLAN2 fail-closed가 nginx 프록시를 거쳐 동작 |
| `GET /requests` 5초 간격 | TanStack Query 폴링 |

## 멀티 노드에 대하여 (질문에서)

OrbStack 내장 k8s는 **단일 노드 전용**(control-plane + worker = `orbstack`). 매니페스트는 노드를 언급하지 않으므로
멀티 노드에 그대로 이식되고, Service 분배도 kube-proxy가 모든 노드에 같은 규칙을 깔아 노드 경계를 넘어 동작한다.
멀티 노드에서만 등장하는 것: 스케줄링(affinity, topologySpread), `podAntiAffinity`로 replica 분산, 노드 장애 시 재생성
(`drain`/`cordon`, PDB), **local-path PV의 노드 고정**(Phase 3), DaemonSet, taint/toleration.
로컬 멀티 노드는 OrbStack Docker 위에 **kind**(control-plane 1 + worker 2) 또는 k3d → Phase 10 뒤 선택 Phase로.

## 다음 Phase로 넘기는 것

- **Phase 7 Ingress**: nginx-ingress 설치 → `/` → frontend, `/api` → backend. 이 LoadBalancer Service는 Ingress 컨트롤러 것으로 대체(frontend는 ClusterIP로 되돌림). `X-Forwarded-For`, 롤링 업데이트 관찰, graceful shutdown
- **선택 Phase (Phase 10 뒤)**: kind 멀티 노드 — 같은 `k8s/manifests/` 적용, Pod 분산, `podAntiAffinity`, `drain`
