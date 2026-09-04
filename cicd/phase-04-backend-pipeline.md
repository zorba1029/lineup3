# Phase 4 — 백엔드 파이프라인 (Jenkinsfile, 수동 트리거로 첫 성공)

**목표**: Phase 3에서 손으로 한 `docker build`를 **Jenkins 파이프라인**이 하게 만든다.
GitHub에서 소스를 clone → 이미지 빌드까지, **Build Now(수동 트리거)** 로 첫 초록불.
**이번 Phase에서 경험하는 것**: Pipeline/Jenkinsfile 개념, Pipeline-as-Code, Jenkins 자격증명(private repo),
Pipeline 잡 생성, DooD가 "잡 안에서" 동작함.

> 이번 Phase는 **빌드까지만**. 테스트(Phase 5)·배포(Phase 6)·자동 트리거(Phase 7)는 뒤에서 하나씩 얹는다.
> "한 번에 하나씩 추가"가 디버깅을 쉽게 만든다.

---

## 개념 — Pipeline / Jenkinsfile

- **Pipeline** = CI/CD 절차를 코드로 기술한 것. Jenkins의 핵심.
- **Jenkinsfile** = 그 파이프라인을 담은 텍스트 파일. **repo 안에 두고 git으로 관리**(Pipeline-as-Code)
  → 파이프라인 변경도 코드 리뷰·이력 관리 대상이 된다. (Jenkins UI에 스크립트를 직접 붙여넣을 수도
  있지만, SCM 방식이 실전 표준)
- **Declarative Pipeline** 문법 뼈대:

```
pipeline {
    agent any            // 어디서 실행할지 (any = Jenkins 빌트인 노드)
    stages {
        stage('이름') {
            steps { ... } // 실제 수행 (sh, echo 등)
        }
    }
    post { ... }          // 성공/실패 후처리
}
```

- **DooD가 잡 안에서도 된다**: `agent any`는 Jenkins 컨테이너(빌트인 노드)에서 실행되는데, 이 컨테이너엔
  Phase 2에서 docker CLI + 소켓을 넣었다. 그래서 `steps`의 `sh 'docker build ...'`가 host Docker로 전달된다.
  > **build 컨텍스트 주의**: `docker build`는 컨텍스트를 클라이언트가 tar로 묶어 데몬에 **전송**하므로,
  > Jenkins 워크스페이스 경로여도 문제없다. (경로를 데몬이 직접 읽는 `docker run -v`의 함정은 Phase 6에서.)

---

## STEP 4.1 — `cicd/Jenkinsfile.backend` 직접 작성

`cicd/Jenkinsfile.backend` 파일 작성:

```groovy
pipeline {
    agent any

    options {
        timestamps()              // 로그에 시간 표시
        disableConcurrentBuilds() // 같은 잡 동시 실행 방지
    }

    environment {
        IMAGE = 'linenb-backend'  // 이미지 이름
    }

    stages {
        stage('Info') {
            steps {
                sh 'docker version'                          // DooD 동작 확인
                echo "Build #${env.BUILD_NUMBER}"            // Jenkins 내장 변수
            }
        }

        stage('Build image') {
            steps {
                // 빌드번호 태그 + latest 태그 (SCM 체크아웃된 워크스페이스의 backend/ 사용)
                sh "docker build -t ${IMAGE}:${env.BUILD_NUMBER} -t ${IMAGE}:latest backend"
            }
        }
    }

    post {
        success { echo "✅ Built ${IMAGE}:${env.BUILD_NUMBER}" }
        failure { echo '❌ Build failed' }
        always  { sh 'docker images linenb-backend' }
    }
}
```

| 요소 | 의미 |
|---|---|
| `agent any` | Jenkins 빌트인 노드(=Jenkins 컨테이너)에서 실행 → docker CLI+소켓 있음 |
| `environment { IMAGE = ... }` | 파이프라인 전역 변수 |
| `env.BUILD_NUMBER` | Jenkins가 매 빌드에 부여하는 번호 → 이미지 태그로 활용 |
| `sh "docker build ... backend"` | Phase 3에서 손으로 한 명령과 동일. `backend`는 워크스페이스 기준 경로 |
| `post { always { ... } }` | 성공/실패 무관하게 항상 실행 (여기선 이미지 목록 출력) |

> **왜 빌트인 노드에서 빌드하나** — 실전에선 보안상 controller에서 빌드를 돌리지 않고 별도 에이전트를
> 쓰지만, 로컬 학습에선 빌트인 노드로 단순화한다. (Phase 9 회고에서 차이 설명)

## STEP 4.2 — CI 파일 커밋 & GitHub push

Jenkins는 **GitHub에서 clone**하므로, 방금 만든 파일들을 올려야 한다. **CI 관련 파일만** 골라서 커밋
(작업 중인 다른 변경은 건드리지 않음):

```bash
git add backend/Dockerfile backend/.dockerignore cicd/
git commit -m "ci: 백엔드 컨테이너화 + Jenkins 파이프라인 스캐폴드"
git push origin main
```

푸시 후 GitHub에서 `cicd/Jenkinsfile.backend`가 보이면 OK.

## STEP 4.3 — Jenkins에 GitHub 자격증명 등록 (private repo)

`lineup2`는 private이라 Jenkins가 clone하려면 인증이 필요하다. **GitHub Personal Access Token(PAT)** 방식:

1. **GitHub에서 PAT 생성**
   - GitHub → Settings → Developer settings → Personal access tokens → **Fine-grained tokens** → Generate
   - Repository access: `zorba1029/lineup2`만 선택
   - Permissions: **Contents: Read-only** (clone만 하면 충분)
   - 생성된 토큰(`github_pat_...`) 복사 (한 번만 보임)

2. **Jenkins에 자격증명 등록**
   - <http://localhost:8090> → Manage Jenkins → **Credentials** → System → Global credentials → **Add Credentials**
   - Kind: **Username with password**
   - Username: GitHub 아이디(`zorba1029`)
   - Password: 방금 만든 **PAT** 붙여넣기
   - ID: `github-lineup2` (파이프라인/잡에서 참조할 이름)
   - Create

## STEP 4.4 — Pipeline 잡 생성

1. Jenkins 대시보드 → **New Item**
2. 이름: `linenb-backend` → **Pipeline** 선택 → OK
3. 설정 화면에서:
   - **Pipeline** 섹션 → Definition: **Pipeline script from SCM**
   - SCM: **Git**
   - Repository URL: `https://github.com/zorba1029/lineup2.git`
   - Credentials: `zorba1029/****** (github-lineup2)` 선택
   - Branch: `*/main`
   - **Script Path**: `cicd/Jenkinsfile.backend`
   - Save

## STEP 4.5 — 첫 빌드 (수동 트리거)

1. 잡 페이지 → **Build Now**
2. 좌측 Build History에 `#1` 생김 → 클릭 → **Console Output**
3. 로그에서 확인:
   - `git clone` (GitHub에서 소스 받음)
   - `docker version` (DooD 동작)
   - `docker build` 단계들 → `naming to ... linenb-backend:1`
   - `✅ Built linenb-backend:1`

> **Stage View**(잡 페이지)에서 각 stage가 초록으로 뜨면 성공.

---

## 완료 기준

- [ ] `cicd/Jenkinsfile.backend`가 GitHub main에 push됨
- [ ] Jenkins 자격증명 `github-lineup2` 등록됨
- [ ] Pipeline 잡 `linenb-backend` 생성 (SCM 방식)
- [ ] Build Now → `#1` 초록불, `docker images`에 `linenb-backend:1` 보임

## 자주 겪는 문제

| 증상 | 원인/해결 |
|---|---|
| `Authentication failed` (clone) | PAT 만료/권한 부족, 또는 Credentials ID 잘못 선택. Contents:Read 확인 |
| `docker: not found` (잡 로그) | Phase 2 커스텀 이미지로 안 떠 있음. `docker exec jenkins docker version` 재확인 |
| `Cannot connect to Docker daemon` | 소켓 마운트 누락 — Phase 2 STEP 2.5 재확인 |
| `no such file or directory: backend` | Script Path/체크아웃 문제. 워크스페이스에 repo 전체가 받아졌는지 |
| Jenkinsfile을 못 찾음 | Script Path 오타(`cicd/Jenkinsfile.backend`), 또는 아직 push 안 됨 |

## 실행 기록 (직접 채우기)

- PAT 생성 방식 (fine-grained/classic):
- 첫 빌드 번호 / 결과:
- Console Output에서 인상 깊은 부분:
- 겪은 이슈 / 메모:
