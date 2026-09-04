# 02 · `deploy-backend.sh`가 실제로 하는 일 (단계별)

`impl/deploy-backend.sh`는 axum 백엔드를 Rust 소스에서부터 EC2에 올려 systemd로 띄우는 단일 스크립트. 첫 호출은 `--bootstrap` 플래그와 함께, 이후 코드 변경 시엔 플래그 없이.

## 0. 사전 조건

- `terraform apply` 완료 후 `impl/infra/config.env` 가 존재 (Terraform이 생성)
- 로컬에 docker가 동작 (Rust 빌드 컨테이너용)
- `~/.ssh/linenb-key.pem` (Terraform이 생성한 키, 0600)
- EC2 인스턴스가 부팅 + UserData 부트스트랩 완료 (`/var/log/linenb-bootstrap.log`에 `bootstrap done`)

## 1. 스크립트 인자

```
./deploy-backend.sh                  # 일반 배포 (빌드 → 교체 → restart)
./deploy-backend.sh --bootstrap      # + Caddyfile / systemd unit / backend.env 업로드
./deploy-backend.sh --skip-build     # 기존 빌드 산출물 그대로 사용 (테스트용)
./deploy-backend.sh --seed           # 배포 후 시드 데이터 적재
```

## 2. 시작 시점에 하는 일 — config 로드 & 체크

```bash
source impl/infra/_lib.sh    # 공통 로깅/유틸 함수
load_config                  # impl/infra/config.env 를 source
require_cmd ssh scp envsubst # 누락 시 즉시 종료
```

`config.env`에서 가져오는 값들 (Terraform이 채워둔 것):

```
EC2_PUBLIC_IP, EC2_USER (=ec2-user), EC2_KEY_PATH
RDS_APP_USER, RDS_APP_PASSWORD, RDS_ENDPOINT, RDS_PORT, RDS_DB_NAME
JWT_SECRET, JWT_ACCESS_TTL_SEC, JWT_REFRESH_TTL_SEC
BACKEND_BIND_ADDR (=127.0.0.1:8080)
BACKEND_CORS_ORIGIN (= https://<cloudfront-domain>)
API_DOMAIN (= zorbahouse.duckdns.org)
ADMIN_EMAIL
```

이후 모든 SSH 호출은:

```bash
ssh_run() { ssh -i $EC2_KEY_PATH -o StrictHostKeyChecking=accept-new -o ConnectTimeout=10 ec2-user@$EC2_PUBLIC_IP "$@"; }
scp_to()  { scp -i $EC2_KEY_PATH -o ... "$@"; }
```

## 3. 단계 [0] — 부트스트랩 완료 확인

```bash
ssh_run "test -f /var/log/linenb-bootstrap.log && grep -q 'bootstrap done' /var/log/linenb-bootstrap.log"
```

실패하면 `confirm` 프롬프트로 사용자가 진행 여부 결정. UserData가 아직 끝나지 않았으면 다음 단계들이 실패할 수 있으므로 보통 더 기다리는 게 안전합니다 (~2~3분).

확인 방법:

```bash
ssh -i ~/.ssh/linenb-key.pem ec2-user@<EIP> 'sudo tail -f /var/log/linenb-bootstrap.log'
```

## 4. 단계 [1] — Docker로 Rust 바이너리 빌드

`infra/backend/build-musl.sh`가 호출됩니다 (이름은 musl이지만 실제로는 gnu 동적 빌드 — README 시행착오 항목 참조).

### 4.1 빌드 환경 선택 로직

```bash
if [ Linux x86_64 ] && [ rustup target installed ]; then
  USE_DOCKER=0      # 로컬 cargo
else
  USE_DOCKER=1      # docker (대부분 macOS arm64는 여기로)
fi
```

### 4.2 Docker 빌드 (macOS arm64에서 보통)

```
docker run --rm --platform=linux/amd64 \
  -v $BACKEND_DIR:/work \
  -v linenb-cargo-registry:/usr/local/cargo/registry  # crate 캐시 (named volume)
  -v linenb-cargo-target:/work/target                  # 빌드 산출물 캐시
  -w /work \
  amazonlinux:2023 \
  bash -c '
    dnf install -y gcc make pkgconfig openssl-devel
    rustup-init … --default-toolchain stable --profile minimal
    cargo build --release --target x86_64-unknown-linux-gnu \
                --bin linenb-backend --bin seed
  '
```

핵심 포인트:

1. **`--platform=linux/amd64`**: macOS arm64에서도 x86_64 컨테이너 강제. EC2가 t3.micro(x86_64)라 amd64 바이너리 필요. Apple Silicon에선 Rosetta로 에뮬레이션되어 빌드가 느려짐 (~10분).
2. **`amazonlinux:2023` 베이스**: EC2와 정확히 같은 glibc 버전(2.34+). alpine(musl) 대신 이걸 쓰는 이유는 transitive dep(`idna_adapter`) edition2024 호환성.
3. **Named volumes (`linenb-cargo-registry`, `linenb-cargo-target`)**: 컨테이너 종료 후에도 crate 캐시 보존. 2회차부터 빌드 시간 10분 → 1~2분.
4. **`--release`**: opt-level=3 + lto="thin" (Cargo.toml 설정). 산출 바이너리 stripped 후 ~6MB.

### 4.3 산출물 호스트로 복사

cargo가 docker volume에 쓰므로 호스트 경로로 꺼냅니다:

```bash
docker run --rm \
  -v linenb-cargo-target:/src \
  -v $BACKEND_DIR/target:/host \
  amazonlinux:2023 \
  bash -c "cp /src/x86_64-unknown-linux-gnu/release/{linenb-backend,seed} /host/x86_64-unknown-linux-gnu/release/"
```

### 4.4 strip + 검증

```bash
strip backend/target/x86_64-unknown-linux-gnu/release/linenb-backend
strip backend/target/x86_64-unknown-linux-gnu/release/seed
# 둘 다 executable 인지 [[ -x ... ]] 체크
```

strip 후 보통:

```
-rwxr-xr-x  linenb-backend  ~6MB
-rwxr-xr-x  seed            ~2MB
```

## 5. 단계 [2] — 부트스트랩 자원 업로드 (`--bootstrap`일 때만)

최초 한 번 또는 Caddyfile/env 변수가 바뀌었을 때 실행.

### 5.1 Caddyfile 변수 치환

```bash
TMP_CADDY=$(mktemp)
export API_DOMAIN ADMIN_EMAIL BACKEND_CORS_ORIGIN
envsubst '${API_DOMAIN} ${ADMIN_EMAIL} ${BACKEND_CORS_ORIGIN}' \
  < infra/caddy/Caddyfile.template > $TMP_CADDY
scp_to $TMP_CADDY ec2-user@<EIP>:/tmp/Caddyfile
```

치환 후 `/tmp/Caddyfile`은 이런 형태:

```caddy
{
    email zorbahouse@gmail.com
}

zorbahouse.duckdns.org {
    encode gzip zstd
    # CORS preflight 빠른 응답
    @cors_preflight { method OPTIONS; header Origin * }
    handle @cors_preflight {
        header Access-Control-Allow-Origin "https://dxxxx.cloudfront.net"
        ...
        respond 204
    }
    header {
        Strict-Transport-Security "max-age=31536000; includeSubDomains"
        ...
    }
    reverse_proxy 127.0.0.1:8080 { ... }
    log {
        output file /opt/linenb/logs/caddy-access.log {
            roll_size 100MiB; roll_keep 5; roll_keep_for 720h
        }
        format json
    }
}
```

### 5.2 systemd unit 업로드

```bash
scp_to infra/systemd/linenb-backend.service ec2-user@<EIP>:/tmp/
```

내용은 다음과 같이 t3.micro 환경에 맞춰져 있음:

```
[Service]
User=ec2-user
WorkingDirectory=/opt/linenb
EnvironmentFile=/opt/linenb/config/backend.env
ExecStart=/opt/linenb/bin/linenb-backend
Restart=always
RestartSec=3

# 리소스 보호 (1GB RAM)
MemoryMax=512M
LimitNOFILE=65535

# 보안 sandbox
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/opt/linenb/logs
```

### 5.3 backend.env 생성 (시크릿 포함)

로컬에서 임시 파일로:

```bash
cat > /tmp/<random>.env <<EOF
DATABASE_URL=mysql://linenb_app:<APP_PW>@<RDS_endpoint>:3306/linenb
JWT_SECRET=<랜덤 48자>
JWT_ACCESS_TTL_SEC=900
JWT_REFRESH_TTL_SEC=2592000
BIND_ADDR=127.0.0.1:8080
CORS_ORIGIN=https://dxxxx.cloudfront.net
RUST_LOG=info,sqlx=warn
EOF
scp_to /tmp/<random>.env ec2-user@<EIP>:/tmp/backend.env
rm /tmp/<random>.env       # 로컬 즉시 삭제
```

### 5.4 EC2에서 sudo로 자리잡기

```bash
ssh_run "sudo bash -se" <<'REMOTE_SCRIPT'
install -m 644 -o root -g root /tmp/Caddyfile /etc/caddy/Caddyfile
install -m 644 -o root -g root /tmp/linenb-backend.service /etc/systemd/system/
install -m 600 -o ec2-user -g ec2-user /tmp/backend.env /opt/linenb/config/backend.env
rm -f /tmp/Caddyfile /tmp/linenb-backend.service /tmp/backend.env

systemctl daemon-reload
systemctl enable linenb-backend       # 다음 부팅부터 자동 시작
systemctl restart caddy               # 새 Caddyfile 적용
REMOTE_SCRIPT
```

이 시점에 **Caddy가 처음으로 zorbahouse.duckdns.org에 대한 Let's Encrypt 인증서를 발급받기 시작**합니다. 방식:

1. Caddy 내부에서 ACME 클라이언트가 Let's Encrypt에 새 인증서 요청
2. http-01 challenge: Let's Encrypt가 `http://zorbahouse.duckdns.org/.well-known/acme-challenge/<token>`을 요청
3. EC2 SG의 80 포트가 0.0.0.0/0에 열려 있으므로 통과
4. Caddy가 토큰 응답
5. Let's Encrypt가 검증 후 인증서 발급, Caddy가 `/var/lib/caddy/.local/share/caddy/...`에 저장
6. 이후 90일마다 자동 갱신 (만료 30일 전 자동 시작)

이 과정이 처음엔 10~30초 걸리므로, 직후 `curl https://zorbahouse.duckdns.org/healthz`가 잠시 실패할 수 있습니다.

## 6. 단계 [3] — 바이너리 원자적 교체

```bash
# .new 접미사로 업로드 (실행 중인 프로세스는 건드리지 않음)
scp_to backend/target/x86_64-unknown-linux-gnu/release/linenb-backend ec2-user@<EIP>:/opt/linenb/bin/linenb-backend.new
scp_to .../seed                                                       ec2-user@<EIP>:/opt/linenb/bin/seed.new

ssh_run "bash -se" <<'REMOTE_SCRIPT'
chmod +x /opt/linenb/bin/linenb-backend.new
chmod +x /opt/linenb/bin/seed.new

# 원자적 rename — 같은 파일시스템 안에서 mv는 원자적이다
mv /opt/linenb/bin/linenb-backend.new /opt/linenb/bin/linenb-backend
mv /opt/linenb/bin/seed.new           /opt/linenb/bin/seed

sudo systemctl restart linenb-backend  # SIGTERM → 새 프로세스 시작
sleep 1
sudo systemctl is-active linenb-backend  # ← 'active' 출력이면 성공
REMOTE_SCRIPT
```

`systemctl restart`의 흐름:

```
1) systemd: linenb-backend 프로세스에 SIGTERM
2) axum이 graceful shutdown — 진행중인 요청 끝까지 처리 후 종료
3) (10초 안에 종료 안 되면 SIGKILL — 본 PoC에선 없는 일)
4) systemd: ExecStart=/opt/linenb/bin/linenb-backend 새 프로세스 fork
5) EnvironmentFile=/opt/linenb/config/backend.env 로드
6) systemd: 'active (running)' 상태
```

다운타임은 보통 **1초 미만**. 그동안 들어온 요청은 Caddy의 `fail_duration 30s` 설정 덕분에 잠시 5xx 후 재시도 시 통과.

## 7. 단계 [4] — 헬스체크

```bash
log "헬스체크 (https://${API_DOMAIN}/healthz)"
for i in {1..20}; do
  curl -fsS --max-time 5 "https://${API_DOMAIN}/healthz" && break
  sleep 3
done

curl -fsS --max-time 5 "https://${API_DOMAIN}/readyz"
```

- `/healthz` — axum이 살아있기만 하면 `ok` 반환 (DB 의존 X)
- `/readyz` — DB 연결까지 확인. `SELECT 1` 성공 시 `ready`

부트스트랩 직후라면 Caddy가 인증서 발급 중일 수 있어 처음 20초가량 실패할 수 있습니다. 그 후 정상.

## 8. 단계 [5] — 시드 데이터 (`--seed`일 때만)

```bash
ssh_run "cd /opt/linenb && sudo -u ec2-user env \$(cat /opt/linenb/config/backend.env | xargs) ./bin/seed"
```

`seed` 바이너리가 `DATABASE_URL`을 읽어 다음 데모 데이터를 멱등 적재:

```
사용자  4명: hong / kim / lee / park  (모두 101동 01라인, 비번 1234)
카테고리별 글 5건
hong의 드릴 글에 kim·lee의 pending offer 2건
```

이미 hong이 존재하면 자동 스킵 (`seed.rs` 내부 검사). 강제 재시드는 `seed -- --reset`.

## 9. 종료 출력

```
────────────────────────────────────────────────────────────────────────
 백엔드 배포 완료.
   URL          : https://zorbahouse.duckdns.org/
   healthz      : https://zorbahouse.duckdns.org/healthz
   readyz       : https://zorbahouse.duckdns.org/readyz
   로그         : ssh -i ~/.ssh/linenb-key.pem ec2-user@<EIP> 'sudo journalctl -u linenb-backend -f'
   Caddy 로그   : ssh ... 'sudo journalctl -u caddy -f'

 다음: ./deploy-frontend.sh
────────────────────────────────────────────────────────────────────────
```

## 10. 전체 타이밍 (실측)

| 단계 | 시간 (첫 실행 / 2회차) |
|---|---|
| [0] config + SSH 확인 | <1초 / <1초 |
| [1] Rust 빌드 (Docker, amd64 에뮬레이션) | 5~10분 / 1~2분 (캐시) |
| [2] 부트스트랩 업로드 (--bootstrap) | 5초 / (스킵) |
| [3] 바이너리 업로드 + restart | 10~20초 / 10~20초 |
| [4] 헬스체크 | 10~30초 (Let's Encrypt) / 1초 |
| [5] seed (--seed) | 5초 |
| **합계** | **첫 배포 ~10분 / 코드 변경 1~3분** |

## 11. 자주 마주치는 이슈

### `bootstrap 미완료` 경고

EC2 UserData가 아직 안 끝남. 보통 부팅 후 3~5분 기다리면 됨. 강제로 계속할 수도 있지만 `--bootstrap`이 systemctl restart caddy를 호출했을 때 caddy가 아직 설치 안 됐다면 실패.

### `Caddy ACME challenge failed`

원인 후보:
- DuckDNS의 A 레코드가 아직 새 IP로 갱신 안 됨 → `dig +short zorbahouse.duckdns.org`로 확인
- 80 포트 SG가 닫혀 있음 → `aws ec2 describe-security-groups`
- Let's Encrypt rate limit (한 주에 같은 도메인 5회) → 며칠 기다림 또는 `acme_ca` staging URL로 임시 전환

### `systemctl is-active linenb-backend` 가 `failed`

```bash
ssh -i ~/.ssh/linenb-key.pem ec2-user@<EIP> 'sudo journalctl -u linenb-backend -n 50 --no-pager'
```

흔한 원인:
- `DATABASE_URL` 비번에 특수문자 포함 → backend.env에서 URL encoding 필요
- 마이그레이션이 안 돌아 테이블이 없음 → `terraform apply` 재실행으로 `null_resource.db_setup` 재트리거

### 빌드 산출물의 `GLIBC_X.XX not found` 에러

Docker 빌드 베이스가 EC2보다 더 최신 glibc면 발생. `amazonlinux:2023`만 쓰면 거의 안 일어남. 만약 발생하면 빌드 베이스 이미지 태그를 EC2와 정확히 맞춰야 합니다.

## 12. 핵심 설계 결정

- **빌드는 로컬, 실행은 EC2**: t3.micro에 Rust 툴체인을 안 깔아도 됨. EC2 디스크/메모리 보호.
- **`.new` → `mv` 원자 교체**: 다운타임 거의 없음. rollback은 이전 바이너리를 보관하면 가능 (현재는 안 함).
- **systemd가 환경변수 로드**: backend 코드에 비밀이 없음. `.env` 파일은 0600으로 ec2-user만 읽음.
- **Caddy가 TLS 전담**: axum은 `127.0.0.1:8080`에만 바인딩 → 외부에서 직접 접근 불가능.
- **`MemoryMax=512M`**: axum이 메모리 누수로 OOM나도 시스템 전체가 죽지 않음. systemd가 재시작.
