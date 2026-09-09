# Phase 8 — 로컬 레지스트리 + 불변 태그 (2026-09-09)

지금까지 클러스터는 OrbStack Docker 저장소를 그대로 봤다(`already present on machine`). Phase 9에서 Jenkins가 빌드한 이미지를
클러스터가 **pull**하는 사슬을 만들기 위해 `registry:2`를 클러스터 밖 Docker 컨테이너로 띄우고, 이미지에 `localhost:5050/`
접두어를 붙여 push한 뒤, 매니페스트 4곳을 레지스트리 경로로 바꿨다. **로컬 이름표를 지우고 apply**해 Events에
`Successfully pulled image "localhost:5050/…"`가 찍히는 것으로 pull 경로를 증명했다.

## 결과 요약

| 항목 | 결과 |
|---|---|
| 레지스트리 | `registry:2` 컨테이너 `registry`, **`localhost:5050`**(맥 5000은 ControlCenter/AirPlay가 점유), 볼륨 `registry-data`, `--restart=always` |
| push | `localhost:5050/linenb-backend:b4336e3` (digest `sha256:03de14…`), `localhost:5050/linenb-frontend:48d2e25` (`sha256:122d07…`) |
| 매니페스트 | backend deployment · expire-cronjob · jobs/seed-job · frontend deployment의 `image:` → `localhost:5050/…` |
| 증명 | backend 첫 Pod `Pulling` → `Successfully pulled … in 81ms`, frontend 첫 Pod `… in 68ms`. 이후 Pod는 `already present` |

```
지금까지:  docker build ──▶ Docker 저장소 ◀── kubelet (같은 데몬)
Phase 8:   docker build ──tag──▶ localhost:5050/… ──push──▶ registry:2 ◀──pull── kubelet (Docker 데몬 경유)
Phase 9:   Jenkins push · 매니페스트 태그 commit ──▶ Argo CD apply ──▶ kubelet pull
```

레지스트리를 클러스터 **밖**에 둔 이유: 실제로도 ECR·Harbor 등 앱 클러스터 바깥의 별도 서비스. Jenkins(Docker 컨테이너)와
kubelet(같은 Docker 데몬)이 둘 다 `localhost:5050`으로 닿는다(Phase 1의 "런타임 = docker" 덕).

## 8-1. registry:2

```bash
docker run -d --name registry --restart=always -p 5050:5000 -v registry-data:/var/lib/registry registry:2
curl -s localhost:5050/v2/_catalog        # {"repositories":[]}
```

- 맥 `lsof -iTCP:5000`에 ControlCenter → 5050 사용
- `127.0.0.0/8` 대역은 Docker가 기본으로 **평문 HTTP 허용**. 다른 IP면 TLS 또는 insecure-registry 설정 필요
- `-v registry-data:/var/lib/registry` = 컨테이너를 지워도 이미지 유지 (Phase 3 PVC와 같은 발상)

## 8-2. 이름 구조 · 태그 · push

```
[레지스트리 호스트[:포트]/]저장소:태그
 localhost:5050/linenb-backend:b4336e3        ← 첫 부분이 레지스트리 주소면 그리로 push
 linenb-backend:b4336e3  (= docker.io/library/…) ← 생략형. push하면 Docker Hub로 가려 함
```

- `docker tag A B` = 복사가 아니라 **같은 IMAGE ID에 이름표 추가** (`docker images`에서 ID 동일 확인)
- **태그는 덮어쓸 수 있고 digest는 불변.** README의 "불변 태그(SHA), `latest` 안 씀"은 규율이지 `registry:2`가 강제하지 않음
  (ECR "immutable tags" 같은 옵션은 강제 가능)
- 레지스트리 API: `/v2/_catalog`, `/v2/<repo>/tags/list`

## 8-3. pull 경로 증명

로컬에 같은 이름이 있으면 `already present`로 끝나 증명이 안 됨 → **`docker rmi localhost:5050/…`로 이름표만 제거**
(이미지 자체는 다른 이름으로 남음) → apply → Docker 데몬이 로컬에서 못 찾고 레지스트리로.

```bash
docker rmi localhost:5050/linenb-backend:b4336e3 localhost:5050/linenb-frontend:48d2e25
kubectl apply -f k8s/manifests/backend/ -f k8s/manifests/frontend/ && kubectl rollout status deploy/backend
kubectl get events --sort-by=.lastTimestamp -o 'custom-columns=TIME:.lastTimestamp,POD:.involvedObject.name,REASON:.reason,MSG:.message' | grep -E "Pulling|Pulled"
```

| 시각 | Pod | 이벤트 |
|---|---|---|
| 09:26:34 | backend 첫 새 Pod | `Pulling` → **`Successfully pulled … in 81ms`** |
| 09:26:35~41 | backend 나머지 둘 | `already present` — 첫 pull이 로컬 이름표를 되살림 |
| 09:31:25 | frontend 첫 새 Pod | **`Successfully pulled … in 68ms`** (Image size 62675136 bytes) |

81ms/68ms인 이유: 레이어는 내용 해시로 로컬에 이미 있어 매니페스트만 전송. **경로**가 레지스트리를 거쳤다는 게 요점.
`imagePullPolicy` 생략(SHA 태그 → `IfNotPresent`)이라 이후엔 캐시 사용.

## 잔 실수 모음

- `locahost` 오타 → `No such image` → frontend는 이름표가 안 떼어져 첫 실험에서 `already present`. 재실행으로 증명
- `kubectl get events … | tail -6`은 뒷부분만 → 첫 Pod의 `Pulling/Successfully pulled`가 잘림. 시간순 전체 + grep

## 다음 Phase로 넘기는 것

- **Phase 9**: Jenkins(Docker 컨테이너, DooD)가 `docker build` → `localhost:5050/…:<SHA>` push → `k8s/manifests/**/deployment.yaml` 태그 갱신 commit·push.
  Argo CD가 `k8s/manifests/` 감시 → 동기화. Secret은 선주입(Phase 3), seed Job은 sync hook 후보
- 레지스트리 정리(garbage collection), 태그 목록 늘어남 → 회고에서
