# Phase 8 — 프론트엔드 파이프라인 (별도 잡, nginx)

**목표**: React/Vite 프론트를 **별도 파이프라인**으로 빌드·배포. 정적 파일을 nginx로 서빙하고,
`/api`는 백엔드로 리버스 프록시. 백엔드와 **독립된 Jenkins 잡**.
**이번 Phase의 학습**: 정적 SPA 배포, node 빌드→nginx 런타임 멀티스테이지, SPA 폴백, 리버스 프록시로
CORS 회피, 파이프라인 분리.

> 백엔드 파이프라인과 구조는 같다(build→deploy→smoke). **새로운 건** node/pnpm 빌드, nginx 서빙,
> `/api` 프록시. 개념 복습 + 프론트 특유의 조각 몇 개.

---

## 개념 — 왜 리버스 프록시인가 (CORS 회피)

프론트(정적)와 백엔드(API)는 오리진이 다르면 **CORS** 문제가 생긴다. 해법으로 **nginx가 정적 파일도
주고 `/api` 요청은 백엔드로 프록시**한다:

```
브라우저 ─▶ http://localhost:8082  (nginx, 한 오리진)
              ├─ /            → 정적 파일 (React 앱)
              └─ /api/v1/...  → proxy_pass → linenb-backend:8080  (같은 오리진처럼)
```

- 브라우저가 보기엔 **모두 같은 오리진(:8082)** → CORS 자체가 발생 안 함.
- 그래서 프론트 빌드 시 `VITE_API_BASE=/api/v1` (상대경로)로 굽는다.
- refresh 쿠키(Path=/api/v1/auth)도 같은 오리진이라 정상 동작.
- **백엔드를 안 건드려도 됨** — 두 파이프라인이 독립.

---

## STEP 8.1 — 프론트 파일 3개 직접 작성

### `frontend/Dockerfile` (멀티스테이지: node 빌드 → nginx)

```dockerfile
# ===== Stage 1: build the SPA =====
FROM node:20-bookworm AS builder
WORKDIR /app
# pnpm 버전 고정: 락파일(9.0) = 로컬 pnpm 10. corepack 기본(최신 11)은 Node22+ 요구라 충돌.
RUN corepack enable && corepack prepare pnpm@10.30.3 --activate
COPY package.json pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile        # 의존성 (락파일 그대로)
COPY . .
ARG VITE_API_BASE=/api/v1                 # 빌드 타임 주입 (상대경로 → 리버스 프록시)
ENV VITE_API_BASE=$VITE_API_BASE
RUN pnpm build                            # tsc -b && vite build → dist/

# ===== Stage 2: serve with nginx =====
FROM nginx:alpine
COPY nginx.conf /etc/nginx/conf.d/default.conf
COPY --from=builder /app/dist /usr/share/nginx/html
EXPOSE 80
```

| 조각 | 의미 |
|---|---|
| `node:20-bookworm AS builder` | 빌드용 node 툴체인 |
| `corepack enable` | node 내장 corepack로 pnpm 사용 |
| `ARG/ENV VITE_API_BASE=/api/v1` | Vite는 빌드 때 env를 **구워넣음** → 상대경로로 |
| `RUN pnpm build` | 타입체크(`tsc -b`) + `vite build` → `dist/` |
| `FROM nginx:alpine` | 런타임은 초경량 nginx (정적 파일만) |
| `COPY --from=builder /app/dist ...` | 빌드 결과(정적 파일)만 복사 |

### `frontend/nginx.conf`

```nginx
server {
    listen 80;

    # API는 백엔드 컨테이너로 프록시 (같은 오리진 → CORS 없음)
    location /api/ {
        proxy_pass http://linenb-backend:8080;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
    }

    # SPA: 정적 파일, 없으면 index.html로 폴백 (React Router 클라이언트 라우팅)
    location / {
        root /usr/share/nginx/html;
        try_files $uri $uri/ /index.html;
    }
}
```

> `try_files ... /index.html` 이 **SPA 폴백**의 핵심. `/requests/5` 같은 클라이언트 라우트로 새로고침해도
> nginx가 index.html을 주고, 이후 라우팅은 React가 한다. 없으면 404 난다.

### `frontend/.dockerignore`

```
node_modules/
dist/
.env
```

## STEP 8.2 — 손으로 빌드·실행·확인 (파이프라인 전에)

```bash
# 빌드
docker build -t linenb-frontend:local frontend

# 실행 (백엔드 네트워크에 붙여야 /api 프록시가 됨)
docker run -d --name linenb-frontend \
  --network impl2_default \
  -p 8082:80 \
  linenb-frontend:local

# 확인
curl -s http://localhost:8082/ | head -5          # index.html 나옴
```

그리고 **브라우저로 <http://localhost:8082> 접속** → 로그인 등 실제 앱 동작 확인 (데모 계정 hong/1234 등).
이러면 **프론트+백엔드가 모두 컨테이너로** 돌아가는 완성형을 눈으로 본다.

> 백엔드 컨테이너(`linenb-backend`)가 떠 있어야 `/api`가 동작한다. 없으면 Phase 6 파이프라인을 한 번
> 돌리거나 `docker start linenb-backend`.

## STEP 8.3 — `cicd/Jenkinsfile.frontend` 작성

```groovy
pipeline {
    agent any
    options { timestamps(); disableConcurrentBuilds() }
    triggers { pollSCM('H/2 * * * *') }

    environment { IMAGE = 'linenb-frontend' }

    stages {
        stage('Info') {
            steps { sh 'docker version'; echo "Build #${env.BUILD_NUMBER}" }
        }
        stage('Build image') {
            steps { sh "docker build -t ${IMAGE}:${env.BUILD_NUMBER} -t ${IMAGE}:latest frontend" }
        }
        stage('Deploy') {
            steps {
                sh '''
                    docker rm -f linenb-frontend || true
                    docker run -d --name linenb-frontend \
                      --network impl2_default \
                      -p 8082:80 \
                      linenb-frontend:latest
                '''
            }
        }
        stage('Smoke test') {
            steps {
                sh '''
                    for i in $(seq 1 15); do
                      if docker run --rm --network impl2_default curlimages/curl:latest \
                           -fsS http://linenb-frontend:80/ -o /dev/null; then
                        echo " -> frontend OK"; exit 0
                      fi
                      echo "  retry $i"; sleep 2
                    done
                    echo "frontend FAILED"; exit 1
                '''
            }
        }
    }
    post {
        success { echo "✅ ${IMAGE}:${env.BUILD_NUMBER} deployed on :8082" }
        failure { echo '❌ failed' }
    }
}
```

> 백엔드와 달리 별도 `Test` 스테이지가 없다 — **타입체크가 `pnpm build`(`tsc -b`)에 포함**돼서, 타입
> 에러가 있으면 Build image가 실패한다(=게이트). 유닛 테스트를 붙이려면 별도 스테이지 추가 가능.

## STEP 8.4 — 커밋 & push & 별도 잡 생성

```bash
git add frontend/Dockerfile frontend/nginx.conf frontend/.dockerignore cicd/
git commit -m "ci: 프론트엔드 파이프라인 (nginx + 리버스 프록시)"
git push origin main
```

Jenkins에서 **새 잡 생성** (Phase 4와 동일, Script Path만 다름):
- New Item → `linenb-frontend` → **Pipeline** → OK
- Pipeline script from SCM → Git → 같은 repo URL + 같은 credentials(`github-lineup2`)
- Branch `*/main`, **Script Path: `cicd/Jenkinsfile.frontend`**
- Save

## STEP 8.5 — 빌드 & 확인

1. `linenb-frontend` 잡 → **Build Now**
2. 4스테이지(Info·Build image·Deploy·Smoke test) 초록 + `-> frontend OK`
3. 브라우저 <http://localhost:8082> → 앱 동작

---

## 완료 기준

- [ ] `frontend/Dockerfile`·`nginx.conf`·`.dockerignore` 작성, 수동 build/run으로 앱 확인
- [ ] `linenb-frontend` 잡 생성, 파이프라인 4스테이지 그린
- [ ] 브라우저에서 컨테이너 프론트 → (프록시)백엔드까지 전체 동작
- [ ] triggers로 push 시 자동 빌드 (백엔드와 동일)

## 자주 겪는 문제

| 증상 | 원인/해결 |
|---|---|
| `/api` 404/502 | 백엔드 컨테이너 미실행 또는 프론트가 `impl2_default` 네트워크 밖. `--network` 확인 |
| 새로고침 시 404 | SPA 폴백 누락. `try_files ... /index.html` 확인 |
| `pnpm: not found` (빌드) | `corepack enable` 빠짐 |
| `No such built-in module: node:sqlite` / `requires Node.js v22+` | corepack 기본 pnpm(11)이 Node 20과 충돌 → `corepack prepare pnpm@10.30.3 --activate`로 고정 (락파일 9.0=pnpm10) |
| `frozen-lockfile` 에러 | 락파일/pnpm 버전 불일치. `corepack prepare pnpm@<버전> --activate`로 고정 |
| 로그인/쿠키 안 됨 | 오리진 불일치. 프록시 경유(:8082 한 오리진)인지, `VITE_API_BASE=/api/v1`로 빌드됐는지 |
| 8082 포트 충돌 | 다른 프로세스 점유. `-p 8083:80`으로 변경 |

## 실행 기록 (직접 채우기)

- 수동 build 이미지 크기:
- 브라우저 동작 확인:
- 파이프라인 4스테이지 결과:
- 겪은 이슈 / 메모:
