# Phase 1 — Jenkins를 Docker 컨테이너로 띄우기

**목표**: Jenkins 공식 이미지를 Docker로 실행하고, 첫 로그인 · 플러그인 설치 · 관리자 계정 생성까지.
**이번 Phase에서 경험하는 것**: `docker run`, 데이터 영속화(volume), 초기 비밀번호, Jenkins 최초 설정 마법사.

이 시점에는 아직 Docker를 "쓰는" 건 없다 — Jenkins 자체를 **올리는** 단계. (Jenkins가 docker 명령을
쓰게 만드는 건 Phase 2 = DooD.)

---

## 개념 — 왜 이렇게 실행하나

| 옵션 | 의미 | 왜 |
|---|---|---|
| `jenkins/jenkins:lts-jdk21` | Jenkins LTS 공식 이미지 | LTS = 안정 버전, 실전에서 쓰는 것 |
| `-p 8090:8080` | host 8090 → 컨테이너 8080(Jenkins UI) | 앱 backend의 8080과 충돌 방지 |
| `-p 50000:50000` | 빌드 에이전트 통신 포트 | 나중에 에이전트 붙일 때 대비 (지금은 예약) |
| `-v jenkins_home:/var/jenkins_home` | **명명 볼륨에 Jenkins 데이터 영속화** | 컨테이너를 지우거나 Phase 2에서 이미지를 바꿔도 플러그인·잡·계정이 살아남음 |
| `--name jenkins` | 컨테이너 이름 고정 | 이후 `docker logs jenkins` 등에서 참조 |

> **핵심**: `jenkins_home` 볼륨이 Jenkins의 "모든 것"(설정·플러그인·잡·빌드 이력)을 담는다.
> 이걸 볼륨에 두었기 때문에 Phase 2에서 컨테이너를 재생성해도 지금 한 설정이 유지된다.

---

## 실행 단계

### STEP 1.1 — Jenkins 컨테이너 실행

```bash
docker run -d \
  --name jenkins \
  -p 8090:8080 \
  -p 50000:50000 \
  -v jenkins_home:/var/jenkins_home \
  --restart unless-stopped \
  jenkins/jenkins:lts-jdk21
```

확인:

```bash
docker ps --filter name=jenkins
```

`STATUS`가 `Up ...`이면 성공. 이미지 최초 pull에 30초~1분 걸릴 수 있다.

### STEP 1.2 — 초기 관리자 비밀번호 확인

Jenkins는 최초 1회 잠금 해제용 임시 비밀번호를 만든다. 두 방법 중 아무거나:

```bash
# 방법 A — 로그에서
docker logs jenkins 2>&1 | grep -A3 "Please use the following password"

# 방법 B — 파일에서 (더 확실)
docker exec jenkins cat /var/jenkins_home/secrets/initialAdminPassword
```
실행결과:
```
❯ docker exec jenkins cat /var/jenkins_home/secrets/initialAdminPassword
> 1d55af25ccdb406cbfd34fe54a5bb515
```

출력된 32자리 문자열을 복사해 둔다.

### STEP 1.3 — 브라우저에서 최초 설정

1. 브라우저로 <http://localhost:8090> 접속
2. **Unlock Jenkins** 화면 → STEP 1.2의 비밀번호 붙여넣기
3. **Customize Jenkins** → **Install suggested plugins** 선택 (권장 세트 자동 설치, 2~5분)
4. **Create First Admin User** → 아이디/비밀번호/이름/이메일 입력 (직접 정한 값 — 기억해둘 것)
5. **Instance Configuration** → Jenkins URL은 기본값(`http://localhost:8090/`) 그대로 → Save and Finish
6. **Start using Jenkins** → 대시보드 도달

---

## 완료 기준 (Definition of Done)

- [ ] `docker ps`에 `jenkins` 컨테이너가 `Up` 상태
- [ ] <http://localhost:8090> 에서 관리자 계정으로 로그인 → 대시보드 보임
- [ ] suggested plugins 설치 완료

## 자주 겪는 문제

| 증상 | 원인/해결 |
|---|---|
| 8090 접속 안 됨 | 컨테이너 아직 부팅 중. `docker logs jenkins`에 "Jenkins is fully up and running" 나올 때까지 대기 |
| 8090 포트 충돌 | 다른 프로세스가 점유. `-p 8091:8080`으로 바꿔 재실행 |
| 비밀번호 파일 없음 | 컨테이너가 아직 초기화 전. 몇 초 후 재시도 |
| 플러그인 설치 실패(네트워크) | 재시도 버튼. 사내망/프록시면 별도 설정 필요 |

## 실행 기록 (직접 채우기)

- 실행 일시:
- Jenkins 버전 (대시보드 우하단):
- 만든 관리자 아이디:
- 겪은 이슈 / 메모:
