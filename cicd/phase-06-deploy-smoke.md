# Phase 6 — 배포 + 스모크테스트 스테이지 (CD)

**목표**: 빌드한 이미지를 파이프라인이 **자동 배포**(컨테이너 교체)하고 `/readyz`로 **스모크테스트**.
여기까지 오면 CI(빌드·테스트)에 이어 **CD(배포)** 까지 자동화된다.
**이번 Phase의 학습**: DooD로 "배포"가 어떻게 일어나는지, 무중단 아닌 단순 교체, 스모크테스트의 위치.

---

## 개념 — DooD에서 "배포"란

Deploy 스테이지에서 Jenkins가 `docker run -d --name linenb-backend ...`를 실행하면, DooD를 통해
**host Docker 데몬**이 컨테이너를 띄운다. 즉 배포된 컨테이너는 Jenkins의 자식이 아니라 **host에서 도는
형제 컨테이너** — Phase 3에서 손으로 띄운 것과 정확히 같은 결과물이다.

```
Jenkins 컨테이너 ──(docker run, DooD)──▶ host 데몬 ──▶ linenb-backend 컨테이너 생성
                                                         (impl2_default, :8080 공개)
                                                         mysql/redis 옆에 나란히
```

- **교체 방식**: `docker rm -f linenb-backend`(기존 제거) → `docker run`(신규). 잠깐 끊기는 단순 교체다
  (무중단 배포는 이 학습 범위 밖 — Phase 9에서 언급).
- **Phase 3의 수동 컨테이너를 이 배포가 대체**한다. 이름(`linenb-backend`)·포트(8080)가 같으므로
  `rm -f`로 정리 후 새 이미지로 띄운다.

## 스모크테스트는 어디서 curl 하나

배포된 컨테이너는 `impl2_default`에 있는데 **Jenkins 컨테이너는 그 네트워크에 없다.** 그래서
Jenkins에서 바로 `curl linenb-backend`가 안 된다. 해법: **일회용 curl 컨테이너를 그 네트워크에 띄워**
`http://linenb-backend:8080/readyz`를 친다.

---

## STEP 6.1 — Jenkinsfile에 Deploy · Smoke test 스테이지 추가

`Build image` 스테이지 **뒤에** 두 스테이지를 추가한다 (stages 블록 안):

```groovy
        stage('Deploy') {
            steps {
                sh '''
                    docker rm -f linenb-backend || true
                    docker run -d \
                      --name linenb-backend \
                      --network impl2_default \
                      -p 8080:8080 \
                      -e DATABASE_URL=mysql://linenb:dev@linenb-mysql:3306/linenb \
                      -e REDIS_URL=redis://linenb-redis:6379 \
                      -e JWT_SECRET=local-dev-secret-at-least-32-bytes-long \
                      -e JWT_ACCESS_TTL_SEC=900 \
                      -e JWT_REFRESH_TTL_SEC=2592000 \
                      -e CORS_ORIGIN=http://localhost:5173 \
                      -e COOKIE_SECURE=false \
                      linenb-backend:latest
                '''
            }
        }

        stage('Smoke test') {
            steps {
                sh '''
                    echo "waiting for /readyz ..."
                    for i in $(seq 1 20); do
                      if docker run --rm --network impl2_default curlimages/curl:latest \
                           -fsS http://linenb-backend:8080/readyz; then
                        echo " -> readyz OK"; exit 0
                      fi
                      echo "  retry $i"; sleep 2
                    done
                    echo "readyz FAILED"; exit 1
                '''
            }
        }
```

| 요소 | 의미 |
|---|---|
| `docker rm -f linenb-backend \|\| true` | 기존 컨테이너 제거(없어도 에러 안 나게 `\|\| true`) |
| `docker run -d ... linenb-backend:latest` | Build image가 찍은 `:latest`를 배포 |
| `-e DATABASE_URL=...linenb@linenb-mysql...` | 런타임은 앱 유저(linenb)면 충분 (테스트만 root 필요) |
| Smoke: `docker run --rm ... curlimages/curl` | **네트워크 위 일회용 curl**로 `/readyz` 확인 |
| 재시도 루프 | 컨테이너 기동 직후 잠깐 not-ready일 수 있어 최대 20회(약 40초) 대기 |

> **시크릿 주의**: 여기선 `JWT_SECRET`을 평문으로 넣었다(로컬 학습). 실전에선 **Jenkins Credentials
> (Secret text) → `withCredentials`로 주입**한다 — Phase 9 개선안. (앞서 비번 노출 사고와 같은 맥락:
> 비밀은 파이프라인 코드에 박지 않는다.)

## STEP 6.2 — 커밋 & push

```bash
git add cicd/Jenkinsfile.backend cicd/
git commit -m "cd: 배포 + 스모크테스트 스테이지 추가"
git push origin main
```

## STEP 6.3 — 빌드 & 확인

1. **Build Now**
2. Stage View: `Info · Test · Build image · Deploy · Smoke test` **5개 모두 초록**
3. Console에서 `-> readyz OK` 확인
4. **host에서 직접 검증** (배포가 실제로 반영됐는지):
   ```bash
   docker ps --filter name=linenb-backend           # 새 컨테이너, 방금 시각 Up
   curl -s http://localhost:8080/readyz              # ready
   docker inspect linenb-backend --format '{{.Config.Image}}'   # linenb-backend:latest
   ```

> 이제 **git push → (Phase 7에서 자동 트리거 붙이면) → 테스트 → 빌드 → 배포 → 스모크**까지
> 손 하나 안 대고 도는 그림이 완성된다. Phase 6까진 아직 수동 Build Now.

---

## 완료 기준

- [ ] 5개 스테이지 모두 초록, `-> readyz OK`
- [ ] host `curl localhost:8080/readyz` → ready (파이프라인이 띄운 컨테이너)
- [ ] `docker inspect`로 배포 이미지가 `linenb-backend:latest`임 확인

## 자주 겪는 문제

| 증상 | 원인/해결 |
|---|---|
| `port is already allocated` 8080 | Phase 3 수동 컨테이너가 아직 점유. `docker rm -f linenb-backend` (스테이지가 하지만 수동 확인) |
| Smoke test 계속 retry 후 실패 | 앱이 DB/Redis 접속 실패. `docker logs linenb-backend`로 원인. env·네트워크 확인 |
| `curlimages/curl` pull 실패 | 네트워크. 또는 `alpine/curl` 등 대체 이미지 |
| 배포는 됐는데 host에서 8080 안 열림 | `-p 8080:8080` 빠졌는지. DooD라 host에 매핑됨 |

## 실행 기록 (직접 채우기)

- 5개 스테이지 결과:
- `/readyz` (host) 응답:
- 배포된 이미지 태그:
- 겪은 이슈 / 메모:
