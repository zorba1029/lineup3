# Phase 7 — 트리거 자동화 (수동 → Poll SCM → 옵션 webhook)

**목표**: 지금까지 수동(Build Now)이던 트리거를 자동화. **git push하면 파이프라인이 스스로 돈다.**
**이번 Phase의 학습**: pull형 트리거(Poll SCM) vs push형 트리거(webhook)의 차이, 로컬 환경 제약.

---

## 개념 — pull형 vs push형 트리거

| 방식 | 원리 | 로컬 적합성 |
|---|---|---|
| **Poll SCM** (이번 채택) | Jenkins가 **주기적으로** GitHub를 확인 → 새 커밋 있으면 빌드 | ✅ inbound 연결 불필요. 로컬에서 바로 됨 |
| **Webhook** | GitHub가 커밋 시 Jenkins로 **즉시 통지** | ⚠️ GitHub가 Jenkins에 닿아야 함 → 로컬은 ngrok 등 필요 |

- Poll은 "당겨오기"(주기 확인), Webhook은 "밀어주기"(즉시). Webhook이 실전 표준(즉시성)이지만,
  로컬 Jenkins는 외부에서 접근이 안 되므로 **Poll SCM으로 시작**한다.
- Poll 간격은 cron 형식. `H/2 * * * *` = 약 2분마다. (`H`=hash, 부하 분산)

---

## STEP 7.1 — Jenkinsfile에 `triggers` 추가

`options { ... }` 블록 **다음**에 `triggers` 블록을 추가한다 (pipeline 최상위):

```groovy
    options {
        timestamps()
        disableConcurrentBuilds()
    }

    triggers {
        pollSCM('H/2 * * * *')   // 약 2분마다 GitHub 변경 확인
    }

    environment {
        IMAGE = 'linenb-backend'
    }
```

## STEP 7.2 — push & "한 번은 수동 실행"

```bash
git add cicd/Jenkinsfile.backend cicd/
git commit -m "ci: Poll SCM 트리거 추가 (2분 주기)"
git push origin main
```

> ⚠️ **중요한 함정**: Declarative Pipeline의 `triggers`는 **그 Jenkinsfile로 빌드가 한 번 돈 뒤에야
> 등록된다.** 그래서 push 후 **Build Now를 한 번 눌러** 새 Jenkinsfile(=triggers 포함)을 Jenkins가
> 읽게 한다. 이 첫 실행 이후부터 폴링이 활성화된다.

## STEP 7.3 — 자동 트리거 검증

1. 아무 사소한 변경을 만든다 (예: README에 공백/주석 한 줄, 또는 백엔드 코드 주석)
2. commit & push
3. **아무것도 누르지 말고 최대 ~2분 대기**
4. 잡 페이지 Build History에 새 빌드가 **저절로** 생김 → 클릭 → 상단에
   **"Started by an SCM change"** 표시 확인

> 이게 뜨면 성공: 사람이 트리거하지 않고 **git push가 파이프라인을 깨웠다.**
> 이제 push → 테스트 → 빌드 → 배포 → 스모크가 완전 자동.

## STEP 7.4 (선택·고급) — Webhook으로 즉시 트리거

즉시성을 원하면 ngrok으로 로컬 Jenkins를 노출해 GitHub webhook을 붙인다:

```bash
# 1) ngrok로 8090 노출 (설치 필요)
ngrok http 8090
# → https://xxxx.ngrok-free.app 같은 공개 URL 발급
```

2. Jenkins: 잡 설정 → Build Triggers → **GitHub hook trigger for GITScm polling** 체크
3. GitHub: repo → Settings → Webhooks → Add webhook
   - Payload URL: `https://xxxx.ngrok-free.app/github-webhook/`
   - Content type: `application/json`
   - 이벤트: Just the push event
4. push하면 **즉시**(폴링 대기 없이) 빌드 시작

> ngrok 무료 URL은 재시작마다 바뀌어 webhook을 다시 설정해야 한다. 학습용으론 Poll SCM으로 충분.

---

## 완료 기준

- [ ] Jenkinsfile에 `triggers { pollSCM(...) }` 추가 후 최초 수동 빌드 1회 (트리거 등록)
- [ ] 이후 push만 했는데 ~2분 내 빌드 자동 시작
- [ ] 자동 빌드 상세에 "Started by an SCM change" 표시

## 자주 겪는 문제

| 증상 | 원인/해결 |
|---|---|
| push해도 자동 빌드 안 생김 | triggers 등록 위해 **최초 수동 빌드 1회** 했는지. 2분 더 대기 |
| 계속 빌드가 도는데 변경 없음 | 정상 아님 — Poll은 변경 있을 때만. `disableConcurrentBuilds`로 중첩은 방지됨 |
| GitHub API rate 경고 | Poll 간격을 늘림 (`H/5 * * * *` 등) |
| webhook이 안 옴(7.4) | ngrok URL 만료/변경, Payload URL 끝 `/github-webhook/` 슬래시 확인 |

## 실행 기록 (직접 채우기)

- Poll 간격 설정값:
- 자동 트리거까지 걸린 시간:
- webhook까지 해봤나 / 결과:
- 겪은 이슈 / 메모:
