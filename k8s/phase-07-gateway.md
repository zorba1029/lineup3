# Phase 7 — Gateway API (Envoy Gateway): 입구를 표준으로 (2026-09-09)

로드맵의 "Ingress(nginx-ingress)"를 **Gateway API**로 바꿨다. ingress-nginx는 2026-03 은퇴, Kubernetes SIG Network의
권고는 Gateway API(2023-10 GA). 구현체는 Envoy Gateway v1.9.1. `Gateway` 한 장으로 Envoy 프록시 + LoadBalancer Service가
생기고, `HTTPRoute` 둘로 `/api`→backend, `/`→frontend를 라우팅했다. `/api`는 이제 **frontend nginx를 거치지 않고**
backend Pod로 직접 가며, Envoy가 **요청 단위**로 세 Pod에 균등 분배(69:66:65). 롤링 재시작 중 341요청 실패 0.

## 결과 요약

| 항목 | 결과 |
|---|---|
| 결정 | Ingress → **Gateway API** (ingress-nginx 은퇴). 구현체 Envoy Gateway (CNCF, Gateway API 전용, YAML 설치) |
| 설치 | `install.yaml` v1.9.1 (Gateway API CRD v1.6.1 포함, 21 CRD, ns `envoy-gateway-system`) — `--server-side` 필수 |
| 매니페스트 | `k8s/manifests/gateway/{gatewayclass,gateway,httproute-backend,httproute-frontend}.yaml` |
| 생성물 | Envoy Pod `envoy-linenb-linenb-<hash>`(2/2) + Service LoadBalancer EXTERNAL-IP `192.168.139.2:80` |
| frontend Service | `LoadBalancer` → **`ClusterIP`** (입구 역할 이양, 80 포트 충돌 방지) |
| 검증 | HTTPRoute Accepted/ResolvedRefs · curl·브라우저 200 · Envoy 로그 `upstream_host` = backend Pod IP 69:66:65 · frontend nginx `/api` 로그 **0** |
| 롤링 업데이트 | `rollout restart` 중 0.1s 간격 로그인 341회 **실패 0** |

## Ingress vs Gateway API

| | Ingress (2015~) | Gateway API (2023 GA~) |
|---|---|---|
| 리소스 | `Ingress` 하나에 규칙 전부 | `GatewayClass` · `Gateway` · `HTTPRoute` — **역할(페르소나) 분리** |
| 표현력 | 경로·호스트, 나머지는 컨트롤러별 어노테이션 | 헤더·쿼리·메서드 매칭, 가중치, 리다이렉트, 리라이트가 **표준 필드** |
| 상태 | 유지되지만 확장 없음. 대표 구현체 은퇴 | 현재 표준. 모든 주요 구현체 지원 |
| lineup3에서 대체한 것 | Phase 6 임시 입구: frontend LoadBalancer Service + frontend Pod nginx의 `/api` 프록시 | Gateway + HTTPRoute |

| 리소스 | 소유자 | 답하는 질문 | 범위 |
|---|---|---|---|
| `GatewayClass` | 인프라 제공자 | 어떤 구현체가 처리하나 (`controllerName`) | 클러스터 전역 |
| `Gateway` | 클러스터 운영자 | 어느 포트·프로토콜 리스너, 누가 붙을 수 있나 (`allowedRoutes`) | namespace |
| `HTTPRoute` | 앱 개발자 | 어떤 경로를 어느 Service로 | namespace, Gateway에 부착 |

## 7-1. frontend Service → ClusterIP

노드 IP의 80 포트는 하나. Envoy Gateway가 만들 LoadBalancer Service와 겹치면 나중 것이 `<pending>` → 먼저 비움.
`type: LoadBalancer` 삭제 → `80/TCP`(NodePort 사라짐), `curl http://192.168.139.2/` → 000 (입구 없음, 정상).

## 7-2. CRD + Envoy Gateway 설치

**CRD**는 k8s API를 확장하는 방법. Gateway API는 표준이지만 본체에 내장되지 않고 CRD로 배포되며, 구현체가 그 리소스를 읽어
프록시를 만든다. `kubectl api-resources`에서 `gateway.networking.k8s.io/v1`(표준)과 `gateway.envoyproxy.io/v1alpha1`(구현체 고유)이
구분됨. `gatewayclasses`만 NAMESPACED false.

```bash
kubectl apply --server-side -f https://github.com/envoyproxy/gateway/releases/download/v1.9.1/install.yaml
kubectl wait --timeout=5m -n envoy-gateway-system deployment/envoy-gateway --for=condition=Available
```

`--server-side`: Gateway API CRD가 `last-applied-configuration` 어노테이션 한도(262KB)보다 커서 일반 apply 거부.
서버 측 apply는 어노테이션 대신 API 서버가 필드 소유권 관리. (Phase 3에서 본 그 어노테이션)
이번 실습 **첫 레지스트리 pull**(`envoyproxy/gateway`, 이후 `envoyproxy/envoy`).

## 7-3. GatewayClass + Gateway

```yaml
# gatewayclass.yaml (클러스터 전역)
spec.controllerName: gateway.envoyproxy.io/gatewayclass-controller     # Envoy Gateway가 인식하는 고정 문자열
# gateway.yaml
spec: {gatewayClassName: eg, listeners: [{name: http, protocol: HTTP, port: 80}]}   # allowedRoutes 기본 = 같은 ns
```

적용 → 컨트롤러가 `envoy-gateway-system`에 **Envoy Deployment(2/2: envoy + 종료 조율 사이드카) + LoadBalancer Service** 생성.
`kubectl get gateway` → ADDRESS `192.168.139.2`, PROGRAMMED True. HTTPRoute 없을 때 curl → Envoy의 빈 **404**(`content-length: 0`).

**겪은 실수**: `controllerName: gatewat.…` 오타 → 에러 없이 **침묵**(ACCEPTED Unknown, 프록시 미생성). 자기 클래스가 아니면
건드리지 않는 게 맞는 동작. 고쳐서 apply → **`Value is immutable`** → `delete gatewayclass eg` 후 재생성 (Gateway는 유지, 자동 재평가).

## 7-4. HTTPRoute

앱별로 하나씩(`backend`: `/api`→`backend:8080`, `frontend`: `/`→`frontend:80`). 겹치면 **더 긴 prefix가 이김**.
status에 `Accepted`(부착) + `ResolvedRefs`(목적지 존재) 두 조건.

```
브라우저 ─▶ 192.168.139.2:80 (Envoy) ─┬─ /api ─▶ backend Pod ×3   (요청 단위 라운드로빈)
                                       └─ /    ─▶ frontend Pod ×2  (정적만 — nginx 프록시는 더 이상 안 탐)
```

### Envoy 접근 로그 (JSON, stdout)

```bash
kubectl logs -n envoy-gateway-system deploy/envoy-linenb-linenb-6f7c32ea -c envoy --tail=200 \
  | grep -oE '"upstream_host":"[^"]*"' | sort | uniq -c          # 69 .48 / 66 .49 / 65 .50
kubectl logs -l app=frontend --prefix --tail=-1 --since=5m | grep -v kube-probe | grep -c "/api/"   # 0 → nginx 우회
```

| | kube-proxy (Service) | Envoy (Gateway) |
|---|---|---|
| 분배 단위 | **연결** (keep-alive면 고정 — Phase 6 nginx 로그가 한 Pod로 몰린 이유) | **요청** (한 연결 안에서도 매 요청 라운드로빈) |
| 목적지 | ClusterIP → iptables → Pod | EndpointSlice를 읽어 **Pod IP로 직접** (`upstream_host`) |
| 층 | L4 | L7 |

- 경로 키는 `x-envoy-origin-path`, `route_name`에 매칭된 HTTPRoute 규칙이 찍힘
- `x-forwarded-for: 192.168.194.1` — Envoy가 붙이지만 LB SNAT 때문에 노드 게이트웨이 IP. 실제 클라이언트 IP는 별도 설정
- `-f` 파이프에서 grep은 `--line-buffered` 필요

## 7-5. 롤링 업데이트 중 요청 단절 실험

0.1s 간격 로그인 60초(341회) 중 `kubectl rollout restart deploy/backend` → **실패 0**.

0인 이유(= graceful shutdown이 생긴 게 아님):
- 기본 전략 `maxSurge 25%`/`maxUnavailable 25%` → 3개 기준 surge 1, unavailable 0 → 항상 Ready 3개 이상
- readiness로 새 Pod가 `/readyz` 200 전엔 트래픽 없음
- Envoy가 EndpointSlice를 직접 봐서 Terminating 즉시 제외
- 요청 지연 수 ms, 10 req/s → SIGTERM 즉사 순간에 진행 중 요청이 거의 없음

깨지는 조건: 수백 ms 요청(업로드·느린 쿼리), 높은 동시성, 웹소켓 같은 장기 연결. 그때의 처방:
- k8s: `lifecycle.preStop.sleep` 수 초 (Terminating 표시 → 목록 제외 → 그 뒤 SIGTERM). 앱 무수정
- 앱: SIGTERM 시 새 연결 거부 + 진행 중 요청 완료 후 종료 (axum `with_graceful_shutdown`)
**증거가 "문제 없음"이라 지금은 수정하지 않음.** (Phase 4의 옛 Pod `Error` 종료는 여전히 사실 — 위 조건이 오면 재검토)

## 잔 실수 모음

- `-- tail=200`(띄어쓰기) → 컨테이너 인자로 해석 / `upsteam_host` 오타 / `gatewayclass.gateway`(`,` 대신 `.`)
- `watch`에서 여러 namespace: `watch -d 'kubectl get …; kubectl get … -n envoy-gateway-system; kubectl get gc,gtw,httproute'`,
  또는 label `gateway.envoyproxy.io/owning-gateway-name=linenb`로 생성물만

## 다음 Phase로 넘기는 것

- frontend nginx의 `/api` 프록시는 이제 안 타는 경로. 로컬 docker 실행·port-forward용으로 남김 (제거는 Phase 11 회고에서 판단)
- **Phase 8**: 로컬 레지스트리 `registry:2` + 불변 태그. Envoy Gateway 설치가 첫 레지스트리 pull이었음
- HTTPS 리스너(443)·TLS 종료, 실제 클라이언트 IP(`externalTrafficPolicy`/`ClientTrafficPolicy`)는 필요 시
