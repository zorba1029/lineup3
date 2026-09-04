# Phase 9 — 회고 (무엇을 만들었나, 실전과의 차이)

Jenkins 설치부터 두 개의 자동 파이프라인까지 손으로 완주했다. 여기서 **무엇을 배웠고**, **실전이라면
무엇을 더 해야 하는지** 정리한다.

---

## 1. 완성한 것 — 전체 그림

```
                      git push (main)
                          │
              ┌───────────┴────────────┐  Poll SCM(~2분)
              ▼                        ▼
   ┌─ linenb-backend 잡 ─┐   ┌─ linenb-frontend 잡 ─┐
   │ Info                │   │ Info                 │
   │ Test (clippy+64)    │   │ Build image          │
   │ Build image         │   │ Deploy (:8082)       │
   │ Deploy (:8080)      │   │ Smoke (/)            │
   │ Smoke (/readyz)     │   └──────────┬───────────┘
   └──────────┬──────────┘              │
              ▼                         ▼
      linenb-backend 컨테이너    linenb-frontend(nginx) 컨테이너
              │                         │ /api 리버스 프록시
              └──────────┬──────────────┘
                         ▼
            linenb-mysql · linenb-redis (Docker)

   전부 host Docker(OrbStack) 위 · Jenkins도 컨테이너(DooD) · impl2_default 네트워크
```

- **Jenkins**: 컨테이너로 운영, DooD(`docker.sock` 마운트)로 host Docker 제어
- **백엔드 파이프라인**: 테스트(통합 64 + clippy) → 이미지 빌드 → 배포 → 스모크, **push 시 자동**
- **프론트 파이프라인**: 빌드(nginx 멀티스테이지) → 배포 → 스모크, **별도 잡**
- **품질 게이트**: 테스트/타입체크 실패 시 배포 중단

## 2. 핵심 개념 정리 (배운 것)

| 개념 | 한 줄 |
|---|---|
| 이미지 vs 컨테이너 | 이미지=틀, 컨테이너=찍어낸 것. `FROM`이 컨테이너의 정체를 정함 |
| DooD | `docker.sock` 공유 → Jenkins의 docker 명령을 host 데몬이 실행 |
| 멀티스테이지 빌드 | 무거운 빌더 + 가벼운 런타임 분리. `COPY --from`으로 결과물만 |
| `.dockerignore` | `target/`·`node_modules/` 제외 — 없으면 컨텍스트 폭증(5.47GB 사건) |
| 명명 볼륨 공유 | DooD에서 워크스페이스를 다른 컨테이너에 넘기는 정석(테스트 스테이지) |
| 컨테이너 네트워킹 | 같은 네트워크에서 **컨테이너 이름**으로 통신(localhost 아님) |
| 품질 게이트 | 앞 스테이지 실패 시 뒤 중단 → 깨진 코드 배포 방지 |
| 리버스 프록시 | nginx가 정적+`/api` 프록시 → 한 오리진 → CORS 회피 |
| SPA 폴백 | `try_files ... /index.html` — 클라이언트 라우팅 새로고침 대응 |
| Poll vs Webhook | 당겨오기(주기) vs 밀어주기(즉시). 로컬은 Poll |
| Pipeline-as-Code | Jenkinsfile을 repo에 두고 git 관리 |

## 3. 실전과의 차이 — 다음에 개선할 것

우선순위 순. **★ = 지금 코드에 바로 반영 가능한 실용 개선.**

### ★ (1) 배포 컨테이너에 재시작 정책
재부팅 후 `linenb-backend`가 안 살아났다(`Exited 137`). Deploy 스테이지의 `docker run`에
`--restart unless-stopped` 추가:
```groovy
docker run -d --name linenb-backend --restart unless-stopped ...
```

### ★ (2) 시크릿을 Jenkins Credentials로
지금 `JWT_SECRET`이 Jenkinsfile에 평문이다(그리고 실제로 phase-01 비번 노출 사고도 겪음). 정석:
```groovy
environment { JWT_SECRET = credentials('jwt-secret') }   // Secret text 자격증명
```
파이프라인 로그에도 마스킹되고, 코드에 값이 안 박힌다.

### (3) 이미지 레지스트리
지금은 이미지가 host 로컬에만 있다. 실전은 **레지스트리**(Docker Hub / GHCR / ECR)에 push하고,
배포 대상 서버가 pull한다. 그래야 **빌드하는 곳 ≠ 배포하는 곳**이 성립.
```
Build → docker push registry/linenb-backend:$TAG
Deploy(원격) → docker pull ... && docker run ...
```

### (4) 배포 대상 = 별도 서버
지금 "배포"는 localhost(개발 머신)다. 실전은 원격 서버(EC2 등)나 오케스트레이터(k8s, ECS, Swarm).
이 repo엔 이미 AWS Terraform 산출물(`infra/`·`aws-deploy/`)이 있으니, CI 산출 이미지를 거기에
얹는 흐름으로 확장 가능.

### (5) 빌드 전용 에이전트
지금은 Jenkins 빌트인 노드(controller)에서 빌드한다. 실전은 보안·확장성 때문에 **별도 에이전트**에서
빌드한다(컨트롤러는 조율만).

### (6) 캐시로 속도 개선
- Jenkins에서 **BuildKit** 활성화(`DOCKER_BUILDKIT=1`) → 빌드 캐시·속도 향상
- Rust: cargo target 캐시 볼륨(지금은 매 빌드 풀 컴파일) — 테스트+빌드 이중 컴파일 완화
- Docker layer 캐시를 의도적으로 활용(매니페스트 먼저 COPY 후 deps 빌드)

### (7) Webhook 즉시 트리거
Poll(2분 지연) 대신 GitHub webhook. 로컬은 ngrok, 실전은 공개 URL.

### (8) 롤백 전략
이미지를 빌드번호로 태깅해뒀으니(`:1`,`:2`...), 문제 시 이전 태그로 재배포하면 롤백. 스크립트/버튼화.

### (9) 오래된 이미지·컨테이너 정리
빌드마다 이미지가 쌓인다. `docker image prune`, 태그 보관 정책 필요.

### (10) 브랜치 전략
지금은 main push=배포. 실전은 PR에선 테스트만, main 머지 시에만 배포 등 분리.

### (11) 노출된 시크릿 히스토리 정리
phase-01 비번이 `c47f67a`에 남아있다. **Jenkins 비번 변경**(권장)으로 무효화했거나, 원하면
`git filter-repo`/BFG로 히스토리 재작성 + force-push.

## 4. 전체 체크리스트 회고

- [x] Jenkins를 Docker로 운영 (DooD)
- [x] 앱 컨테이너화 (backend 멀티스테이지, frontend nginx)
- [x] CI: 통합 테스트 64 + clippy 품질 게이트
- [x] CD: 자동 배포 + 스모크테스트
- [x] Poll SCM 자동 트리거
- [x] 백엔드·프론트 파이프라인 분리
- [ ] (선택) 위 §3 개선안 중 골라서 적용

## 5. 다음에 해볼 만한 것 (골라서)

1. **§3-(1),(2) 적용** — 재시작 정책 + 시크릿 credentials화 (가장 실용적, 30분)
2. **레지스트리 + 원격 배포** — `infra/`의 AWS와 연결 (실전 CD의 정수)
3. **Webhook 전환** — 즉시 트리거 경험
4. **k8s/Compose 배포** — 오케스트레이터로 확장

---

## 마무리

Jenkins 설치 → DooD → 컨테이너화 → 파이프라인 → 테스트 게이트 → 자동 배포 → 자동 트리거 →
프론트까지, **CI/CD의 뼈대를 손으로 전부 밟았다.** 남은 건 "로컬 학습"을 "실전 운영"으로 옮기는
§3의 항목들 — 필요할 때 하나씩 얹으면 된다.
