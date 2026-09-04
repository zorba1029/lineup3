# Phase 5 — 테스트 스테이지 (통합 64개 + clippy)

**목표**: 파이프라인에 **Test 스테이지**를 추가. clippy(경고=에러) + 전체 테스트 64개(단위 35 + 통합 29)를
CI에서 실행. 테스트가 실패하면 이미지 빌드로 넘어가지 않게(품질 게이트).
**이번 Phase의 핵심 학습**: **"DB/Redis가 필요한 통합 테스트를 CI에서 어떻게 돌리나"** — 이게 CI의 진짜 난제.

---

## 난제 — 테스트 컨테이너가 필요로 하는 두 가지

통합 테스트(`#[sqlx::test]`)는 실행 시 **살아있는 MySQL(root) + Redis**가 필요하다. 그리고 테스트를
돌리려면 **Rust 툴체인**도 필요한데, Jenkins 컨테이너엔 Rust가 없다. 그래서 **일회용 `rust` 컨테이너**를
띄워 그 안에서 `cargo test`를 돌린다. 이 컨테이너가 두 가지에 닿아야 한다:

| 필요 | 어떻게 |
|---|---|
| ① **소스 코드** (체크아웃된 워크스페이스) | `jenkins_home` **볼륨을 공유 마운트** → rust 컨테이너가 워크스페이스를 봄 |
| ② **MySQL·Redis** | `--network impl2_default` 로 기존 DB 컨테이너와 같은 네트워크 |

### ① 이 Phase의 핵심 개념 — DooD 볼륨 공유

DooD에서 Jenkins 워크스페이스는 `jenkins_home` **명명 볼륨** 안에 있다
(`/var/jenkins_home/workspace/linenb-backend`). host 경로가 아니라서 `-v /some/host/path`로는 못 준다.

**해법**: 새 컨테이너에도 **같은 명명 볼륨을 마운트**한다. 명명 볼륨은 데몬이 관리하므로 이름으로
공유 가능 — rust 컨테이너가 `-v jenkins_home:/var/jenkins_home` 하면 **같은 워크스페이스 파일을 그대로**
보게 된다.

> **비교**: `docker build`는 컨텍스트를 클라이언트가 tar로 전송하므로 이 문제가 없었다(Phase 4).
> 하지만 `docker run -v`의 마운트 경로는 **데몬(host)이 해석**하므로, 워크스페이스를 넘기려면
> 명명 볼륨 공유가 정석이다. 이게 DooD의 가장 중요한 실전 패턴.

---

## STEP 5.1 — `cicd/Jenkinsfile.backend`에 Test 스테이지 추가

기존 파일을 아래처럼 수정한다 (`Info`와 `Build image` 사이에 `Test` 추가):

```groovy
pipeline {
    agent any

    options {
        timestamps()
        disableConcurrentBuilds()
    }

    environment {
        IMAGE = 'linenb-backend'
    }

    stages {
        stage('Info') {
            steps {
                sh 'docker version'
                echo "Build #${env.BUILD_NUMBER}"
            }
        }

        stage('Test') {
            steps {
                sh '''
                    docker run --rm \
                      --network impl2_default \
                      -v jenkins_home:/var/jenkins_home \
                      -v cargo_registry:/usr/local/cargo/registry \
                      -w "$WORKSPACE/backend" \
                      -e DATABASE_URL=mysql://root:dev@linenb-mysql:3306/linenb \
                      -e REDIS_URL=redis://linenb-redis:6379 \
                      rust:1-bookworm \
                      sh -c "rustup component add clippy && cargo clippy --all-targets -- -D warnings && cargo test"
                '''
            }
        }

        stage('Build image') {
            steps {
                sh "docker build -t ${IMAGE}:${env.BUILD_NUMBER} -t ${IMAGE}:latest backend"
            }
        }
    }

    post {
        success { echo "✅ Built & tested ${IMAGE}:${env.BUILD_NUMBER}" }
        failure { echo '❌ Pipeline failed' }
        always  { sh 'docker images linenb-backend' }
    }
}
```

| 옵션 | 의미 |
|---|---|
| `--network impl2_default` | MySQL/Redis 컨테이너와 같은 네트워크 (②) |
| `-v jenkins_home:/var/jenkins_home` | 워크스페이스(소스) 공유 (①) — **이번 Phase 핵심** |
| `-v cargo_registry:/usr/local/cargo/registry` | 크레이트 다운로드 캐시 → 재실행 시 빨라짐 |
| `-w "$WORKSPACE/backend"` | cwd를 backend/로 (`migrations = "./migrations"` 해석 위해) |
| `-e DATABASE_URL=...root@linenb-mysql...` | **root** 필요 (`#[sqlx::test]`가 임시 DB CREATE/DROP) |
| `-e REDIS_URL=...linenb-redis...` | 테스트는 테스트별 prefix로 키 격리 |
| `sh -c "cargo clippy ... && cargo test"` | clippy 게이트 통과해야 test 실행 |

> **Test를 Build image 앞에 둔 이유**: 테스트/클리피 실패 시 stage가 실패하고 파이프라인이 멈춰
> **깨진 코드로 이미지를 만들지 않는다**(품질 게이트). Declarative Pipeline은 기본적으로 stage 실패 시 중단.

## STEP 5.2 — 전제조건 확인 (MySQL/Redis 실행 중)

테스트가 붙을 DB가 떠 있어야 한다:

```bash
docker compose up -d mysql redis
docker ps --filter name=linenb-mysql --filter name=linenb-redis
```

## STEP 5.3 — 커밋 & push

```bash
git add cicd/Jenkinsfile.backend
git commit -m "ci: 테스트 스테이지 추가 (clippy + 통합 64)"
git push origin main
```

## STEP 5.4 — 빌드 & 확인

1. 잡 페이지 → **Build Now** (`#2`)
2. **Console Output**에서:
   - `Test` 스테이지에서 rust 컨테이너가 뜨고 → 크레이트 컴파일(최초 몇 분) → clippy → `cargo test`
   - `running 35 tests` (단위) + 통합 테스트들 → `test result: ok. 64 passed`
   - 통과해야 `Build image` 스테이지 진입
3. **Stage View**에 `Info · Test · Build image` 3개가 모두 초록

> **일부러 실패시켜 보기(선택)**: 테스트 하나를 깨서 push → Test 스테이지 빨강 → Build image 안 돌고
> 파이프라인 실패. 품질 게이트가 작동함을 눈으로 확인. (확인 후 되돌리기)

---

## 완료 기준

- [ ] `Test` 스테이지가 통합 64개 + clippy 통과 (`64 passed`)
- [ ] 테스트 통과 후에만 `Build image` 실행됨
- [ ] Stage View 3개 스테이지 초록

## 자주 겪는 문제

| 증상 | 원인/해결 |
|---|---|
| `Can't connect to MySQL server 'linenb-mysql'` | mysql 컨테이너 미실행 또는 네트워크 미지정. STEP 5.2 + `--network impl2_default` |
| `Access denied for user` | root/비번(`dev`) 확인. `#[sqlx::test]`는 root 필요 |
| `No such file or directory (os error 2)` migrations | cwd 문제. `-w "$WORKSPACE/backend"` 확인 |
| `error: could not find Cargo.toml` | 워크스페이스 공유 안 됨. `-v jenkins_home:...` 및 `$WORKSPACE` 경로 확인 |
| 매번 컴파일이 느림 | 정상(일회용 컨테이너). `cargo_registry` 캐시로 다운로드는 절약. target 캐시는 Phase 9 개선안 |
| clippy 경고로 실패 | 코드 경고 존재. 로컬 `cargo clippy --all-targets -- -D warnings`로 먼저 잡기 |
| `'cargo-clippy' is not installed` | 공식 `rust` 이미지에 clippy 미포함 → `sh -c`에 `rustup component add clippy &&` 선행 (Jenkinsfile 반영됨) |

## 실행 기록 (직접 채우기)

- 첫 Test 스테이지 소요 시간:
- 테스트 결과 (passed 수):
- 일부러 실패 실험 했나 / 결과:
- 겪은 이슈 / 메모:
