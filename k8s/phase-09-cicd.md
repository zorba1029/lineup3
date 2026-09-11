# Phase 9 — CI/CD: Jenkins(CI) + Argo CD(CD) (2026-09-10 ~ 11)

git을 사이에 두고 두 시스템이 이어받는 사슬을 완성했다. 사람은 코드만 push한다.

```
개발자 push (backend/**) ──pollSCM 2분──▶ Jenkins #N
   Test(임시 mysql·redis 컨테이너, clippy+70 tests) → Build → push localhost:5050/…:<SHA>
   → sed로 매니페스트 태그 갱신 → commit(author jenkins) → push main
                                          │
                                 Argo CD poll 3분 ──▶ OutOfSync → 자동 sync ──▶ 롤링 업데이트
```

**엔드투엔드 실측**: `3b448d4` push 09:20:59 → Jenkins #8 → commit `b740238` 09:24:28 → Argo sync 09:28:04 → 새 Pod
09:28:04~07, 로그에 `version="0.1.0"`. **7분 5초, 수동 개입 0.** (대부분 poll 대기. webhook이면 1분대)

## 결과 요약

| 항목 | 결과 |
|---|---|
| Argo CD | v3.5.2, ns `argocd`, `--server-side` 설치. UI는 port-forward 8443 (자체 서명 인증서) |
| Application | `k8s/argocd/application.yaml` — `k8s/manifests`(recurse) → `linenb`, automated+prune+selfHeal. 15개 리소스 인수(Secret·seed Job 제외) |
| repo 자격증명 | **lineup3는 private** → Secret `lineup3-repo`(label `argocd.argoproj.io/secret-type=repository`), PAT `lineup3-argocd` Contents **Read-only** |
| Jenkins | 기존 `jenkins` 컨테이너 재사용. 잡 `lineup3-backend`·`lineup3-frontend` (Pipeline from SCM, `ci/Jenkinsfile.*`) |
| CI 자격증명 | credential `github-lineup3` = PAT `lineup3-jenkins` Contents **Read and write** (checkout + push) |
| 드리프트 | `kubectl scale --replicas=1` → selfHeal이 **같은 초**에 3으로 복구 |
| 이미지 | backend `1aa25eb`·`3b448d4`, frontend `f75000d`·`e6d7e96`(둘은 digest 동일 — 소스 무변경) |

## 9-1. Argo CD 설치

```bash
kubectl create namespace argocd
kubectl apply --server-side -n argocd -f https://raw.githubusercontent.com/argoproj/argo-cd/v3.5.2/manifests/install.yaml
kubectl wait --timeout=5m -n argocd deploy --all --for=condition=Available
kubectl -n argocd get secret argocd-initial-admin-secret -o jsonpath='{.data.password}' | base64 -d
kubectl port-forward svc/argocd-server -n argocd 8443:443      # https://localhost:8443  admin
```

| 컴포넌트 | 역할 |
|---|---|
| `argocd-server` | UI·API |
| `argocd-repo-server` | git clone, 매니페스트 렌더링 |
| `argocd-application-controller` (StatefulSet) | 비교·동기화·health 판정 |
| `argocd-redis` / `dex` / `notifications` / `applicationset` | 캐시 / SSO(미사용) / 알림 / 다중 앱 생성 |

- Argo CD의 조정 루프 = Deployment의 조정 루프를 한 층 위(git ↔ 클러스터)에서
- port-forward는 **UI 볼 때만** 필요. 감시·sync·selfHeal은 무관. `connection reset by peer` 로그는 브라우저가 연결을 먼저 끊은 것(무해)
- 초기 비밀번호는 UI에서 변경 후 `argocd-initial-admin-secret` 삭제

**겪은 실수**: URL 오타(`mainifests`) → 404. 이어서 `create namespace && apply`를 재실행 → AlreadyExists로 `&&` 뒤가 안 돎 → "no matching resources". 실패한 부분만 따로 실행.

## 9-2. Application

```yaml
spec:
  source: {repoURL: https://github.com/zorba1029/lineup3.git, targetRevision: main, path: k8s/manifests, directory: {recurse: true}}
  destination: {server: https://kubernetes.default.svc, namespace: linenb}
  syncPolicy: {automated: {prune: true, selfHeal: true}}
```

- `k8s/argocd/`에 둠 — `manifests/` 안이면 Argo가 자기 정의를 관리하는 재귀
- `.yaml/.yml/.json`만 읽음 → `secret.yaml.example` 무시 (Phase 3 결정 유효)
- `prune`은 Argo가 추적하는 것만 삭제 → 선주입 Secret·`k8s/jobs/` 안전

### private repo → 자격증명

`SYNC STATUS Unknown` + `ComparisonError: authentication required: Repository not found` (GitHub는 private repo에 존재 여부를 숨김).
`.gitignore`의 "public 레포" 주석은 lineup2 잔재 — lineup2·3 모두 private.

```bash
read -s GH_TOKEN                                   # PAT lineup3-argocd (Contents: Read-only)
kubectl -n argocd create secret generic lineup3-repo --from-literal=type=git \
  --from-literal=url=https://github.com/zorba1029/lineup3.git --from-literal=username=zorba1029 --from-literal=password="$GH_TOKEN"
kubectl -n argocd label secret lineup3-repo argocd.argoproj.io/secret-type=repository
kubectl -n argocd annotate application linenb argocd.argoproj.io/refresh=hard --overwrite
```

### 첫 sync에서 Pod가 안 갈린 이유 (예측 정정)

`rollout restart`가 넣은 `restartedAt` 어노테이션이 git에 없어 롤링 업데이트를 예상했으나 **Synced, Pod 그대로**.
Argo는 `kubectl apply`처럼 **3-way 비교**: git에도 last-applied에도 없고 클러스터에만 있는 필드 = "다른 주체의 것" → 안 건드림.
정확한 표현은 "git이 관리하는 필드에서 벗어난 값을 되돌린다".

## 9-3. selfHeal

`kubectl scale deploy/backend --replicas=1` (11:06:15) → Argo가 live watch로 감지 → sync 시작 **11:06:15** → replicas 3 복구.
옛 Pod 둘은 이미 Terminating이라 새 Pod 둘 생성. RS는 Pod 수를, Argo는 RS의 정의를 지킨다.
→ 이제 `kubectl scale/set image/edit`는 git이 관리하는 필드에 한해 무력. 바꾸려면 git.

## 9-4. Jenkins — `ci/Jenkinsfile.backend`

| 부분 | 설명 |
|---|---|
| `parameters.FORCE` | `changeset`은 직전 빌드와의 차이라 첫 빌드엔 비어 있음. **`parameters {}`는 한 번 파싱 후에야 등록** → 첫 "Build Now"(전부 skip) 뒤 "Build with Parameters → FORCE" |
| `env.SHA` | `git rev-parse --short HEAD` = 이미지 태그 |
| Test | 빌드마다 `ci-<번호>` 네트워크에 mysql·redis 임시 컨테이너, `mysqladmin ping` 대기, `post.always`에서 제거. rust 컨테이너는 `-v jenkins_home:/var/jenkins_home -w ${WORKSPACE}/backend`(DooD) |
| Build & Push | `localhost:5050/linenb-backend:${SHA}` |
| Update manifest | `sed -i -E "s#(image: …:)[0-9a-f]+#\1${SHA}#"` 3파일 → 변경 없으면 종료 → commit → `git push … HEAD:main` (detached HEAD라 `HEAD:main`). 토큰은 `withCredentials` → 로그 `****` 마스킹 |
| 루프 방지 | ci commit은 `k8s/`만 → 다음 poll 빌드는 `changeset backend/**` 불일치로 Info만 |

**토큰 2개인 이유** — 최소 권한: Argo는 읽기만(`lineup3-argocd` Read-only), Jenkins는 push(`lineup3-jenkins` Read and write).
하나로도 동작하지만 유출 시 피해 범위가 역할만큼으로 제한됨. 실제 조직은 Deploy Key/GitHub App/봇 계정.

**겪은 실수 (Jenkins 왕복이 느려 특히 아픔)**
- `dpipeline` → `No such DSL method`. 고쳐도 **push 전엔 Jenkins가 옛 파일**을 읽음 — Jenkins·Argo는 GitHub만 본다
- `${seq 1 30)`, `--slient`, `/var/jenkins_hone`, `redis://…:6379/linenb`(DB 번호 자리), `rust:1-bookword`, 변수명 불일치(`GITHUB_USER` vs `GH_USER`), `HEAD:lineup3-argocd`
- `git add … & git commit`(`&` 하나) → 두 git이 `index.lock` 충돌
- push 403 `Write access to repository not granted` → credential에 read-only 토큰이 들어 있었음
- frontend: `timestamp()`, `withCrententials([suernamePassword(`, `$(REGISTRY}`(명령 치환) → sed 괄호 불일치
- `Unable to find ci/Jenkinsfile.frontend` → 아직 push 안 함

## 9-5 · 9-6. 엔드투엔드 / frontend

- main.rs 한 줄(`version = env!("CARGO_PKG_VERSION")`) push → 7분 5초 뒤 새 Pod, 로그 `version="0.1.0"`
- `ci/Jenkinsfile.frontend` = backend에서 Test 제거, `IMAGE`·`MANIFESTS`·`changeset 'frontend/**'`만 다름. Dockerfile의 `tsc -b`가 게이트
- Jenkins 컨테이너는 UTC → commit 시각 +9h
- `DEPRECATED: legacy builder` = Jenkins 이미지에 buildx 없음. 동작엔 무관

## 운영 습관 (Phase 9 이후)

- **매니페스트의 `image:` 태그는 Jenkins 소유.** 손으로 안 바꿈. 작업 전 `git pull --ff-only`
- `kubectl apply`는 실험용. 영구 변경은 git → Argo
- 배포 확인: `kubectl get application -n argocd`, Argo UI History

## 다음 Phase로 넘기는 것

- **Phase 10 Kustomize**: `sed` 대신 `images:` 필드 + `kustomize edit set image`. dev/prod 오버레이
- seed Job → Argo sync hook(`argocd.argoproj.io/hook: PostSync`) 후보. Argo UI를 Gateway HTTPRoute로(호스트명·TLS)
- webhook(ngrok)으로 poll 대기 제거는 선택
