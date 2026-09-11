# Phase 10 (소형) — Kustomize: 태그의 진실을 한 곳으로 (2026-09-11)

`k8s/manifests/`를 Kustomize 묶음으로 만들고(`kustomization.yaml`의 `resources:` + `images:`), Argo CD를 Kustomize 소스로
전환하고, Jenkins의 `sed` 3파일 갱신을 `kustomize edit set image` 한 줄로 바꿨다. dev/prod 오버레이는 하지 않음(클러스터 하나).

## 결과 요약

| 항목 | 결과 |
|---|---|
| `k8s/manifests/kustomization.yaml` | `resources:` 15파일 명시(gitignore된 `secret.yaml` 제외) + `images:` 두 항목(`newTag`) |
| 검증 | `kubectl kustomize` 15 리소스, `kubectl diff -k` → spec 차이 0 (Argo `tracking-id` 어노테이션만) |
| Argo | `directory.recurse` 제거 → 자동 감지 `sourceType=Kustomize`, Synced, Pod 무변경 |
| Jenkins | `docker run … registry.k8s.io/kustomize/kustomize:v5.7.1 edit set image A=A:SHA` → `git add kustomization.yaml` |
| 엔드투엔드 | push `c06a1f6` → backend #17 commit `df89819` → frontend #10 commit `b692cac` → Argo sync → Pod `c06a1f6`/`df89819` |

## 10-1. kustomization.yaml

```
k8s/manifests/*.yaml (순수 YAML 그대로)  +  kustomization.yaml (resources / images)
   ──▶ kubectl kustomize · Argo CD 렌더링 ──▶ 최종 YAML
```

- **템플릿 없음.** 원본 파일은 순수 YAML. Helm을 안 고른 이유
- `images[].name` = 원본 `image:`에서 태그를 뺀 이름. Deployment·CronJob 어디든 매칭. `newTag`가 덮어씀 →
  원본 파일의 태그는 의미 없는 기본값이 됨
- `resources`에 git에 없는 파일(`secret.yaml`)을 넣으면 Argo 렌더링 실패 → 제외
- 겪은 실수: `redis/reployment.yaml` → kustomize가 파일 존재를 검사해 즉시 에러 (Argo도 같은 검사)

```bash
kubectl kustomize k8s/manifests | grep -E "^kind:|image:"
kubectl diff -k k8s/manifests        # exit 1이지만 내용은 tracking-id 어노테이션 제거뿐 = spec 동일
```

**`kubectl apply -k`는 하지 않는다.** Argo의 `argocd.argoproj.io/tracking-id`를 벗겨 냄. diff까지만.

## 10-2. Argo → Kustomize 소스

`directory: {recurse: true}` 두 줄 제거. 경로에 `kustomization.yaml`이 있으면 Argo가 자동으로 Kustomize 타입.
git push와 Application apply를 연달아(불일치 상태는 렌더링 에러로 멈출 뿐 prune은 안 하지만 깔끔하게).
`kubectl get application linenb -n argocd -o jsonpath='{.status.sourceType}'` → `Kustomize`.

## 10-3. Jenkins `sed` → `kustomize edit set image`

```groovy
MANIFESTS = 'k8s/manifests'
sh '''
    docker run --rm -v jenkins_home:/var/jenkins_home -w "${WORKSPACE}/${MANIFESTS}" \
      registry.k8s.io/kustomize/kustomize:v5.7.1 \
      edit set image ${REGISTRY}/${IMAGE}=${REGISTRY}/${IMAGE}:${SHA}
    git add ${MANIFESTS}/kustomization.yaml
    …
'''
```

- Jenkins 이미지에 kustomize가 없어 **컨테이너로**(rust와 같은 DooD 패턴). kubectl 내장 버전과 동일한 v5.7.1
- YAML을 정식 파싱해 고치니 sed 정규식 함정 소멸. 바뀌는 파일이 하나로 고정
- `k8s/jobs/seed-job.yaml`은 CI 대상에서 제외(일회성, 실행 시 태그 맞춤)
- **`kustomize edit`는 파일을 정규 형식으로 다시 쓴다** — 첫 commit이 39줄(주석 제거, 들여쓰기, `newName:` 추가), 이후 3줄

겪은 실수:
- `sh '''` 안의 `// sed` — 셸에서 `//`는 주석이 아님(루트 경로) → `set -e`로 스테이지 실패. 셸 주석은 `#`
- 이미지 경로 `registry.k8s.io/kustomize:v5.7.1` → `kustomize/kustomize` (두 번)

### CI 두 잡의 push 경쟁

두 잡이 같은 commit에서 동시에 돌면 나중 push가 `rejected (fetch first)`. 이번엔 잡별 poll 오프셋(`H/2`의 `H`) 덕에
순차 실행되어 안 일어남. 처방: push 전 `git fetch origin main && git rebase origin/main` (+재시도).
`kustomization.yaml`의 backend/frontend `newTag`는 한 줄 떨어져 있어 rebase 병합이 깨끗함.

## 안 한 것 (의도)

- dev/prod 오버레이(`overlays/prod/kustomization.yaml`에 `patches:`로 replicas·리소스 한도·호스트명) — 클러스터가 하나라 체감 없음.
  구조만: `base/` + `overlays/<env>/`, Argo Application을 오버레이 경로로
