# Phase 10 (보너스) — monorepo 경로 필터 (불필요한 빌드 막기)

**문제**: frontend·backend가 한 repo에 있는데 두 잡이 같은 repo를 Poll → **아무거나 push하면 둘 다 빌드·배포**된다
(frontend만 바꿔도 backend가 몇 분 재컴파일 + 순간 다운타임). 낭비.

**해결**: 경로 기반 필터를 **두 계층**에 건다.

| | 방식 | 작동 계층 | 효과 |
|---|---|---|---|
| ① | Git **Included Regions** | **트리거** — 잡이 시작하는가 | 관련 없는 변경엔 잡이 **아예 안 뜸** |
| ② | Jenkinsfile **`when { changeset }`** | **스테이지** — 스테이지를 도는가 | 잡은 떠도 관련 스테이지만 실행 |

> 실전 정석은 **둘 다** — ①로 트리거를 막고, ②로 "수동 빌드/양쪽 동시 변경" 같은 경우까지 방어.

---

## ① Included Regions (Jenkins UI, 잡별 설정)

각 잡 → **Configure** → Pipeline 섹션 → SCM(Git) → **Add Additional Behaviour** →
**"Polling ignores commits in certain paths"** → **Included Regions**에 아래를 입력(한 줄에 하나, Java 정규식):

**`linenb-backend` 잡:**
```
backend/.*
cicd/Jenkinsfile\.backend
```

**`linenb-frontend` 잡:**
```
frontend/.*
cicd/Jenkinsfile\.frontend
```

Save. (Included Regions = "이 경로가 바뀐 커밋에만 폴링이 반응". 여러 줄은 OR)

- `backend/.*` = backend/ 아래 모든 파일
- `cicd/Jenkinsfile\.backend` = 그 잡의 파이프라인 정의가 바뀌면 재빌드해야 하므로 포함 (`.`은 정규식이라 `\.`로 이스케이프)
- `cicd/`의 노트·README만 바뀐 push는 **두 잡 다 안 뜸** (문서는 배포 불필요 — 올바른 동작)

### ① 검증

1. 두 잡의 현재 마지막 빌드 번호를 적어둔다.
2. **frontend만** 바꾼다 (예: `frontend/src` 아무 파일에 주석 한 줄) → commit & push
3. ~2분 대기
4. 결과:
   - `linenb-frontend` 잡: 새 빌드 뜸 ("Started by an SCM change") ✅
   - `linenb-backend` 잡: **새 빌드 없음** ✅ (트리거 안 됨 = 성공)
5. (반대로) backend만 바꿔 push → backend만 뜨는지 확인

---

## ② `when { changeset }` (Jenkinsfile, 코드)

트리거는 통과해 잡이 떠도, **관련 경로가 안 바뀌었으면 스테이지를 스킵**한다. 각 실제 작업 스테이지에
`when`을 건다.

**`cicd/Jenkinsfile.backend`** — Test/Build/Deploy/Smoke에 적용. 매 스테이지에 반복하지 않도록,
"관련 변경 있음"을 한 번 계산해 재사용하거나, 스테이지별 `when`을 건다. 가장 단순한 형태:

```groovy
        stage('Test') {
            when { anyOf { changeset "backend/**"; changeset "cicd/Jenkinsfile.backend" } }
            steps { ... }
        }
        stage('Build image') {
            when { anyOf { changeset "backend/**"; changeset "cicd/Jenkinsfile.backend" } }
            steps { ... }
        }
        // Deploy, Smoke test도 동일하게
```

**`cicd/Jenkinsfile.frontend`** — `frontend/**` 로 동일하게.

> `changeset`은 **직전 성공 빌드 이후 바뀐 파일**과 비교(ant glob). 자동 트리거 빌드에선 그 커밋들의
> 변경을 본다.

### ② 알아둘 함정

- **수동 `Build Now`**: 직전 빌드 이후 SCM 변경이 없으면 `changeset`이 false → **스테이지 전부 스킵**된다.
  "빌드 눌렀는데 아무것도 안 함"으로 보일 수 있음(의도된 동작이지만 헷갈림). 강제로 돌리려면 관련 파일을
  건드리거나, `when`에 파라미터 예외를 두기도 한다.
- **첫 빌드/이력 없음**: 비교 대상이 없으면 changeset 처리가 도구/버전에 따라 다름.
- ① 이 이미 트리거를 걸러주므로, 자동 빌드에서 ②는 대개 항상 true다. ②의 실익은 **수동 빌드·엣지
  케이스 방어**.

### ② 검증

1. Jenkinsfile 2개 수정 → commit & push (이 push는 `cicd/Jenkinsfile.*` 변경이라 ①필터상 해당 잡이 뜸)
2. 이후 frontend만 바꿔 push → frontend 잡은 스테이지 실행, (혹시 backend 잡이 떠도) backend 스테이지는 스킵됨 확인

---

## 완료 기준

- [ ] ① 두 잡에 Included Regions 설정 → frontend-only push가 backend 잡을 **안 깨움**
- [ ] ② 두 Jenkinsfile에 `when { changeset }` → 관련 없는 스테이지 스킵
- [ ] 두 계층(트리거/스테이지)의 차이를 설명할 수 있음

## 실행 기록 (직접 채우기)

- ① 검증: frontend-only push 시 backend 잡 반응:
- ② 검증: 스킵된 스테이지:
- 겪은 이슈 / 메모:
