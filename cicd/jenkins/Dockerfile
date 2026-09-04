# Jenkins LTS + docker CLI (DooD용)
# host의 docker.sock을 마운트해 쓸 것이므로 데몬은 설치하지 않는다 - CLI만 얹는다.
FROM jenkins/jenkins:lts-jdk21

USER root

# Docker 공식 apt 저장소에서 docker CLI만 설치 한다.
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

# 이후 실행 시 -u root로 띄워 소켓 권한 문제를 회피한다 (STEP 2.5)
USER jenkins
