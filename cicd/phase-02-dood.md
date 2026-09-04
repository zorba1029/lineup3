# Phase 2 — Jenkins가 Docker를 쓸 수 있게 (DooD)

**목표**: Jenkins 컨테이너 안에서 `docker` 명령이 동작하고, 그 명령이 **host의 Docker 데몬**을
움직이게 만든다 (= DooD, Docker-outside-of-Docker).
**이번 Phase에서 경험하는 것**: 컨테이너에 도구가 없다는 걸 직접 확인 → 커스텀 이미지 빌드 →
`docker.sock` 마운트 → 컨테이너 재생성(볼륨 덕에 설정 유지) → 검증.

---

## 개념 — DooD가 뭐고 왜 이렇게 하나

Jenkins는 파이프라인에서 "이미지를 빌드하고 컨테이너를 실행"해야 한다. 방법은 둘:

| 방식 | 원리 | 평가 |
|---|---|---|
| **DooD** (우리 선택) | host의 `/var/run/docker.sock`을 Jenkins에 마운트. Jenkins의 `docker` 명령이 **host Docker 데몬**에 전달됨 | 단순·표준. 빌드한 이미지/컨테이너가 host에 그대로 생겨 기존 mysql/redis와 같은 곳에서 보임 |
| DinD | Jenkins 안에 **별도** Docker 데몬(`--privileged`) | 격리는 좋지만 복잡, 캐시·네트워크 분리 |

DooD의 핵심 통찰: **"Jenkins 안의 docker"와 "host의 docker"가 같은 데몬을 가리킨다.**
그래서 Jenkins가 `docker ps` 하면 host에서 돌던 `linenb-mysql`, `linenb-redis`가 그대로 보인다.

두 가지가 모두 필요하다:
1. **docker CLI(클라이언트)** — Jenkins 이미지엔 없다 → 커스텀 이미지로 설치
2. **docker.sock(데몬 통로)** — `-v`로 마운트

---

## 실행 단계

### STEP 2.1 — 없다는 걸 직접 확인 (일부러)

```bash
docker exec jenkins docker version
```

`docker: not found` (또는 유사) 에러가 정상이다. **Jenkins 공식 이미지에는 docker CLI가 없다.**
이게 우리가 커스텀 이미지를 만드는 이유.

### STEP 2.2 — host의 docker.sock 위치 확인

```bash
ls -l /var/run/docker.sock
```

파일(소켓)이 보이면 OK. (OrbStack/Docker Desktop 모두 이 경로에 소켓을 제공)
만약 없다면 알려줄 것 — 경로가 다른 환경일 수 있다.

### STEP 2.3a — `cicd/jenkins/Dockerfile` 직접 작성

`cicd/jenkins/Dockerfile` 파일을 만들어 아래 내용을 작성한다. 각 줄의 의미는 그 아래 표 참고.

```dockerfile
# Jenkins LTS + docker CLI (DooD용)
# host의 docker.sock을 마운트해 쓸 것이므로 데몬은 설치하지 않는다 — CLI만 얹는다.
FROM jenkins/jenkins:lts-jdk21

USER root

# Docker 공식 apt 저장소에서 docker CLI만 설치
RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates curl gnupg lsb-release && \
    install -m 0755 -d /etc/apt/keyrings && \
    curl -fsSL https://download.docker.com/linux/debian/gpg \
      | gpg --dearmor -o /etc/apt/keyrings/docker.gpg && \
    chmod a+r /etc/apt/keyrings/docker.gpg && \
    echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.gpg] \
https://download.docker.com/linux/debian $(lsb_release -cs) stable" \
      > /etc/apt/sources.list.d/docker.list && \
    apt-get update && \
    apt-get install -y --no-install-recommends docker-ce-cli && \
    rm -rf /var/lib/apt/lists/*

# 이후 실행 시 -u root 로 띄워 소켓 권한 문제를 회피한다 (STEP 2.5).
USER jenkins
```

| 지시어 | 의미 | 왜 |
|---|---|---|
| `FROM jenkins/jenkins:lts-jdk21` | **베이스 이미지** 상속 | Jenkins가 이미 가진 모든 것 위에 얹는다 |
| `USER root` | 빌드 중 root로 전환 | 패키지 설치엔 권한 필요 (베이스는 기본 `jenkins` 유저) |
| `RUN apt-get ... docker-ce-cli` | **빌드 시점**에 명령 실행 → 결과가 이미지 레이어로 구움 | Docker 공식 저장소 등록 후 **CLI만** 설치 |
| ↳ `docker-ce-cli` (≠ `docker-ce`) | 클라이언트만, 데몬 제외 | 데몬은 host 것을 쓴다 (DooD) |
| ↳ `&& \` 체이닝 | 여러 명령을 **한 레이어**로 | 레이어 수 최소화 + 캐시/정리 정확 |
| ↳ `rm -rf /var/lib/apt/lists/*` | apt 캐시 삭제 | 이미지 크기 축소 |
| ↳ `--no-install-recommends` | 권장 패키지 생략 | 이미지 축소 |
| `USER jenkins` | 다시 jenkins 유저로 | 기본 사용자를 root로 남기지 않는 관행 (실행 시엔 `-u root` 별도) |

### STEP 2.3b — 커스텀 이미지 빌드

```bash
docker build -t linenb-jenkins cicd/jenkins
```

이 명령의 해부:

| 조각 | 의미 |
|---|---|
| `docker build` | Dockerfile을 읽어 **이미지**(실행 템플릿)를 만든다 |
| `-t linenb-jenkins` | 결과 이미지에 **이름(tag)** 부여 → 이후 `docker run linenb-jenkins`로 참조 |
| `cicd/jenkins` | **빌드 컨텍스트**(디렉토리). Docker가 여기서 `Dockerfile`을 찾고, `COPY` 가능 범위도 이 안 |

> **"커스텀 빌드"의 뜻**: 이미 만들어진 이미지를 그대로 `pull`하는 게 아니라, 기존 이미지(`FROM`)
> 위에 우리만의 레이어(docker CLI)를 얹어 **새 이미지를 직접 굽는 것**. 결과물은 로컬 이미지
> `linenb-jenkins:latest`. 최초 빌드는 base pull + apt로 1~3분, 이후는 캐시로 빠름.

> **이미지 vs 컨테이너**: 이미지는 붕어빵 **틀**, 컨테이너는 그 틀로 찍어낸 **붕어빵**. `build`로 틀을
> 만들고(STEP 2.3), `run`으로 붕어빵을 찍는다(STEP 2.5).

### STEP 2.4 — 기존 컨테이너 정지·삭제 (볼륨은 남긴다)

```bash
docker stop jenkins
docker rm jenkins
```

> ⚠️ `docker rm`은 **컨테이너만** 지운다. `jenkins_home` **볼륨은 남는다** → Phase 1에서 한
> 플러그인·계정·설정이 그대로 유지된다. (볼륨을 지우려면 `docker volume rm`을 따로 해야 함)

### STEP 2.5 — 소켓을 마운트해 재생성

```bash
docker run -d \
  --name jenkins \
  -u root \
  -p 8090:8080 \
  -p 50000:50000 \
  -v jenkins_home:/var/jenkins_home \
  -v /var/run/docker.sock:/var/run/docker.sock \
  --restart unless-stopped \
  linenb-jenkins
```

새로 추가된 두 옵션:

| 옵션 | 뜻 | 왜 |
|---|---|---|
| `-v /var/run/docker.sock:/var/run/docker.sock` | host Docker 데몬 통로 마운트 | DooD의 핵심 |
| `-u root` | 컨테이너를 root로 실행 | 소켓 권한 문제를 로컬 학습에서 단순 회피 (아래 주석) |

> **`-u root`에 대한 정직한 주석**: 마운트된 소켓은 host의 소유권을 그대로 갖는다. 비-root
> `jenkins` 유저(uid 1000)는 접근 권한이 없어 `permission denied`가 나기 쉽다. 로컬 학습에서는
> root 실행이 가장 마찰 없는 길이다. **실전에서는** root 대신 (a) jenkins 유저를 host의 docker
> 그룹 GID에 `--group-add`로 넣거나, (b) 전용 빌드 에이전트/rootless Docker를 쓴다. Phase 9 회고에서 다룬다.

### STEP 2.6 — DooD 동작 검증 (핵심)

```bash
# 1) Jenkins 안에서 docker가 되는가
docker exec jenkins docker version

# 2) 결정적 증거 — Jenkins가 host의 컨테이너를 그대로 본다
docker exec jenkins docker ps
```

2번 출력에 (기존에 compose로 띄운) `linenb-mysql`, `linenb-redis`가 보이면 **DooD 성공**.
Jenkins 안의 docker와 host의 docker가 같은 데몬을 가리킨다는 증거다.

> 만약 mysql/redis가 안 떠 있으면 `docker compose up -d mysql redis`로 먼저 띄운 뒤 다시 확인.

---

## 완료 기준

- [ ] `docker exec jenkins docker version` — 클라이언트/서버 버전 모두 출력
- [ ] `docker exec jenkins docker ps` — host의 컨테이너 목록이 보임 (linenb-* 확인)
- [ ] <http://localhost:8090> 재접속 시 Phase 1의 계정으로 로그인됨 (볼륨 유지 증명)

## 자주 겪는 문제

| 증상 | 원인/해결 |
|---|---|
| `permission denied ... docker.sock` | `-u root`로 재생성했는지 확인 (STEP 2.5) |
| `Cannot connect to the Docker daemon` | 소켓 마운트 누락 또는 host Docker 미실행. `-v /var/run/docker.sock:...` 확인 |
| 재접속 시 최초 설정 마법사가 또 나옴 | 볼륨이 유지 안 됨 — `-v jenkins_home:...` 빠졌는지 확인 |
| `docker build` 느림 | 최초 base 이미지 pull. 이후 캐시됨 |

## 실행 기록 (직접 채우기)

- STEP 2.1 에러 메시지:
- STEP 2.6 `docker ps`에 보인 컨테이너:
- 겪은 이슈 / 메모:
