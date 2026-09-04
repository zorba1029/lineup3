# 01 · Terraform이 실제로 하는 일 (단계별)

`impl/infra/terraform/` 디렉터리에서 `terraform apply`가 호출되었을 때 일어나는 모든 일을 자원 단위로 풀어 적은 문서.

## 0. 파일 레이아웃과 역할

| 파일 | 역할 |
|---|---|
| `versions.tf` | terraform ≥1.5, providers (aws ~5.60, random, null, local, http, tls) |
| `providers.tf` | aws provider + default_tags (`Project/Owner/Env/ManagedBy`) |
| `variables.tf` | 30여 개 입력 변수 (sensitive 표시 포함) |
| `terraform.tfvars` | 사용자가 채우는 실제 값 (gitignore) |
| `locals.tf` | `name_prefix`, `api_domain`, `my_ip_cidr`, `s3_bucket` 등 파생값 |
| `data.tf` | shopping-list가 이미 가진 VPC/Subnet/RDS/RDS SG/EIP/AMI 조회 |
| `random.tf` | JWT 시크릿, RDS 앱 비번, EC2 키페어 자동 생성 |
| `network.tf` | linenb 전용 EC2 SG + RDS SG에 3306 인바운드 룰 추가 |
| `compute.tf` | EC2 인스턴스 + UserData + EIP 이관 + DuckDNS 초기 등록 |
| `database.tf` | linenb DB / 앱 사용자 / 마이그레이션 — EC2를 베스천 삼아 실행 |
| `frontend.tf` | S3 버킷 + CloudFront(OAC) + 버킷 정책 |
| `outputs.tf` | 산출물 + `../config.env` 자동 생성 (deploy-*.sh 재사용용) |
| `userdata.sh.tftpl` | EC2 부트스트랩 스크립트 템플릿 |

## 1. `terraform init`

처음 1회 또는 `versions.tf`가 변경됐을 때 실행.

```
1) .terraform/ 디렉터리 생성
2) hashicorp registry에서 provider 다운로드:
   - hashicorp/aws ~5.60
   - hashicorp/random ~3.6
   - hashicorp/null ~3.2
   - hashicorp/local ~2.5
   - hashicorp/http ~3.4
   - hashicorp/tls ~4.0
3) provider 바이너리를 .terraform/providers/ 에 캐시
4) backend 초기화 (현재는 로컬 backend, terraform.tfstate)
5) .terraform.lock.hcl 생성/갱신 — provider 버전 lock
```

provider 바이너리는 OS/아키텍처별로 다운로드되며 macOS arm64에서 ~150MB.

## 2. `terraform plan -out tfplan`

`.tf` 파일들을 파싱해 **의도된 상태**를 계산하고, `terraform.tfstate`(현재 상태) + AWS API(실시간 상태)와 비교해 차이를 출력.

### 2.1 입력 수집 단계

```
1) terraform.tfvars + TF_VAR_* 환경변수 → variables.tf 의 변수에 바인딩
   - 시크릿(sensitive=true)은 출력에서 (sensitive value)로 마스킹
2) data 블록을 모두 실행 (AWS API GET, HTTP GET)
3) locals.tf 평가
```

### 2.2 data 블록 실제 호출

| data | 호출되는 API | 결과로 얻는 것 |
|---|---|---|
| `aws_caller_identity.current` | `sts:GetCallerIdentity` | account_id |
| `aws_region.current` | (local) | region name |
| `http.my_ip` | GET checkip.amazonaws.com | 본인 퍼블릭 IP (SG 룰용) |
| `aws_ssm_parameter.al2023_ami` | `ssm:GetParameter` | 최신 AL2023 AMI ID |
| `aws_vpc.existing` | `ec2:DescribeVpcs` | shopping-list VPC ID/CIDR |
| `aws_subnet.public` | `ec2:DescribeSubnets` | 퍼블릭 서브넷 정보 |
| `aws_db_instance.shared` | `rds:DescribeDBInstances` | RDS endpoint/address/port/SG 목록 |
| `aws_security_group.rds` | `ec2:DescribeSecurityGroups` | RDS SG의 ID/룰 |
| `aws_eip.existing` | `ec2:DescribeAddresses` | 기존 EIP의 AllocationId/public_ip |
| `aws_key_pair.existing` (count) | `ec2:DescribeKeyPairs` | 키페어 검증 (재사용 시) |

이 단계에서 `var.existing_eip_public_ip`로 지정된 IP가 실제로 존재하지 않거나 다른 계정 소유면 `plan`이 즉시 실패합니다.

### 2.3 plan이 출력하는 변경 (첫 apply 기준)

```
Plan: 13 to add, 0 to change, 0 to destroy.

# random_password.jwt_secret        will be created
# random_password.rds_app           will be created
# tls_private_key.ec2[0]            will be created
# local_sensitive_file.ec2_private_key[0]  will be created
# aws_key_pair.this[0]              will be created
# aws_security_group.ec2            will be created
# aws_vpc_security_group_ingress_rule.ssh / http / https / rds_from_linenb_ec2  (4개)
# aws_instance.api                  will be created
# aws_eip_association.api           will be created
# null_resource.duckdns_register    will be created
# null_resource.db_setup            will be created
# aws_s3_bucket.web                 will be created
# aws_s3_bucket_public_access_block.web  will be created
# aws_s3_bucket_policy.web          will be created
# aws_cloudfront_origin_access_control.web  will be created
# aws_cloudfront_distribution.web   will be created
# local_sensitive_file.config_env[0]  will be created
```

총 20여 개 리소스. 시크릿 출력은 `(sensitive value)`로 가려집니다.

## 3. `terraform apply tfplan`

저장된 plan을 그대로 실행. dependency DAG가 결정되고, **leaf 자원부터 동시 생성**됩니다 (기본 동시성 10).

### 3.1 Dependency DAG (실제 실행 순서)

```
[1] random_password.jwt_secret      ─┐
    random_password.rds_app          │  ← 동시 (다른 자원에 의존 안 함)
    tls_private_key.ec2[0]           │
                                     │
[2] local_sensitive_file.ec2_         ─ tls_private_key.ec2 에 의존
    private_key[0]
    aws_key_pair.this[0]              ─ tls_private_key.ec2 에 의존
                                     
[3] aws_security_group.ec2          ─ data.aws_vpc.existing 에 의존
                                     
[4] aws_vpc_security_group_         ─ aws_security_group.ec2 에 의존
    ingress_rule.{ssh,http,https}    
    aws_vpc_security_group_         ─ aws_security_group.ec2 + 
    ingress_rule.rds_from_linenb_ec2   data.aws_security_group.rds 에 의존
                                     
[5] aws_instance.api                ─ aws_security_group.ec2 +
                                       aws_key_pair.this[0] +
                                       data.aws_subnet.public +
                                       data.aws_ssm_parameter.al2023_ami 에 의존
                                       (UserData에 duckdns 토큰 주입)
                                     
[6] aws_eip_association.api         ─ aws_instance.api +
                                       data.aws_eip.existing 에 의존
                                       (← shopping-list에서 EIP를 떼어내 attach)

[7] null_resource.duckdns_register  ─ aws_eip_association.api 에 의존
                                       (local-exec로 curl https://www.duckdns.org/update)

[8] null_resource.db_setup          ─ aws_eip_association.api +
                                       aws_vpc_security_group_ingress_rule.ssh +
                                       aws_vpc_security_group_ingress_rule.rds_from_linenb_ec2 에 의존
                                       (이 자원이 가장 오래 걸림 — 자세히 후술)

[9-A] aws_s3_bucket.web             ─ 의존 없음
[9-B] aws_cloudfront_origin_access_   ─ 의존 없음
       control.web
                                     
[10] aws_s3_bucket_public_access_   ─ aws_s3_bucket.web 에 의존
     block.web
                                     
[11] aws_cloudfront_distribution.   ─ aws_s3_bucket.web +
     web                              aws_cloudfront_origin_access_control.web 에 의존
                                     
[12] aws_s3_bucket_policy.web       ─ aws_s3_bucket.web +
                                       aws_cloudfront_distribution.web 에 의존
                                       (정책에 distribution ARN을 명시)

[13] local_sensitive_file.config_   ─ 위 자원들 모두에 의존 (값 인용)
     env[0]                           → ../config.env 가 생성됨
```

`[9-A]`~`[11]` (S3/CF 라인)과 `[5]`~`[8]` (EC2/DB 라인)은 **병렬 진행**됩니다. CloudFront 자체는 enabled 상태로 만들어지지만 `wait_for_deployment = false`라 backend 라인을 기다리지 않고 즉시 다음 단계로.

### 3.2 단계별 소요 시간 (실측)

| 단계 | 시간 | 비고 |
|---|---|---|
| `[1]`~`[4]` | ~3초 | random/tls/key/SG는 거의 즉시 |
| `[5]` EC2 run-instances | ~30~60초 | `pending → running` 까지 |
| `[6]` EIP reassociate | ~2초 | shopping-list EC2에서 떼어 lineup EC2에 붙임 |
| `[7]` DuckDNS | ~1초 | curl 한 번 |
| `[8]` null_resource.db_setup | ~3~5분 | SSH 대기 + cloud-init mariadb105 설치 대기 포함 |
| `[9]`~`[11]` S3 + CF | ~30초 | CF distribution 등록은 즉시. 전역 배포는 5~10분 추가 (apply 대기 X) |
| `[13]` config.env | <1초 | 로컬 파일 쓰기 |

총 첫 apply 약 **5~7분**.

## 4. 각 자원이 실제로 호출하는 AWS API

### 4.1 EC2 인스턴스 (`aws_instance.api`)

```
ec2:RunInstances
  ├─ ImageId        = ssm으로 받아온 AL2023 AMI
  ├─ InstanceType   = t3.micro
  ├─ KeyName        = linenb-key (또는 사용자가 지정한 기존 키)
  ├─ SubnetId       = data.aws_subnet.public.id
  ├─ SecurityGroupIds = [aws_security_group.ec2.id]
  ├─ UserData       = base64( userdata.sh.tftpl 을 templatefile()로 치환한 결과 )
  ├─ BlockDeviceMappings = [{xvda: gp3 20GB, encrypted, delete-on-terminate}]
  ├─ MetadataOptions = {http_tokens=required, hop_limit=1}  ← IMDSv2 강제
  └─ TagSpecifications = [Name=linenb-prod-api, Role=backend, +default_tags]

ec2:DescribeInstances  ← `running` 상태 polling
```

UserData는 EC2가 부팅하면서 cloud-init이 실행. 이 시점에 다음이 이루어집니다:

```bash
# /var/log/linenb-bootstrap.log 에 진행상황 기록
dnf -y update
dnf -y install mariadb105 git tar gzip cronie         # ← mysql client 포함

# Caddy 설치 (COPR 대신 GitHub Releases 직접 다운로드 — AL2023 대응)
CADDY_VERSION="2.10.0"
curl https://github.com/caddyserver/caddy/releases/download/v$CADDY_VERSION/caddy_${CADDY_VERSION}_linux_amd64.tar.gz
→ /usr/bin/caddy

# caddy 시스템 사용자 + /etc/caddy + /var/lib/caddy 디렉터리
# 공식 dist 리포에서 caddy.service unit 가져와 /etc/systemd/system/

# 디렉터리 생성
/opt/linenb/bin       (ec2-user)
/opt/linenb/config    (ec2-user)
/opt/linenb/logs      (caddy   ← access log 작성용)

# DuckDNS 갱신 cron 설치 (5분 주기)
/opt/linenb/bin/duckdns-update.sh
/etc/cron.d/linenb-duckdns

systemctl enable caddy
systemctl enable crond
```

부트스트랩 완료까지 보통 **2~3분**. 끝나면 로그 마지막 줄에 `[linenb] === bootstrap done ===`.

### 4.2 EIP 이관 (`aws_eip_association.api`)

```
ec2:AssociateAddress
  ├─ InstanceId         = aws_instance.api.id
  ├─ AllocationId       = data.aws_eip.existing.id
  └─ AllowReassociation = true
```

`AllowReassociation=true` 덕분에 AWS가 한 번의 API 호출로:

1. 옛 인스턴스(shopping-list EC2)에서 EIP를 떼어내고
2. 새 인스턴스(linenb EC2)에 즉시 붙임

DuckDNS 도메인이 가리키던 IP는 그대로이므로 **DNS 갱신이 필요 없습니다**. 다만 shopping-list EC2는 이 순간 퍼블릭 IP를 잃습니다 (인스턴스 자체는 살아있지만 외부에서 접근 불가).

### 4.3 DuckDNS 초기 등록 (`null_resource.duckdns_register`)

local-exec provisioner — Terraform이 호스트 머신에서 직접 실행:

```bash
curl -fsS "https://www.duckdns.org/update?domains=${duckdns_subdomain}&token=${duckdns_token}&ip=${eip}" \
  | grep -q "^OK$"
```

성공하면 `OK` 응답. EIP가 이미 그대로라 사실상 변동 없는 호출이지만, 트리거(`ip = data.aws_eip.existing.public_ip`)가 바뀌면 (예: EIP를 정말로 새 것으로 교체한 경우) 재실행되어 DuckDNS의 A 레코드를 갱신합니다.

이후에는 EC2 안의 cron이 5분마다 같은 호출을 반복해서, EIP가 어쩌다 떨어져나가도 자동 복구.

### 4.4 RDS DB / 사용자 / 마이그레이션 (`null_resource.db_setup`)

가장 까다로운 부분. RDS가 프라이빗이라 로컬에서 직접 mysql 못 함 → **EC2를 베스천으로**.

```
[Terraform local-exec] (사용자 머신)
   │
   │ 1) SSH 대기 루프 — 최대 5분
   │    for i in 1..60: ssh ec2-user@$EIP "command -v mysql"
   │
   │ 2) 마이그레이션 SQL 파일들을 EC2의 /tmp/ 로 scp
   │
   │ 3) ssh ec2-user@$EIP bash <<'INNER' ... 'INNER'
   │     # 여기는 EC2 위에서 실행
   │     │
   │     │ a) mysql -h $RDS_ENDPOINT -u admin -p$ROOT_PW -e "SELECT 1"
   │     │    (보안그룹이 EC2 SG에서 3306 허용하므로 OK)
   │     │
   │     │ b) CREATE DATABASE IF NOT EXISTS linenb;
   │     │    CREATE USER IF NOT EXISTS 'linenb_app'@'%' IDENTIFIED BY '$APP_PW';
   │     │    ALTER USER ...  ← 비번 회전 시도 시 항상 최신화
   │     │    GRANT ALL PRIVILEGES ON linenb.* TO 'linenb_app'@'%';
   │     │    FLUSH PRIVILEGES;
   │     │
   │     │ c) 마이그레이션 SQL 순차 적용 (앱 사용자로):
   │     │    for sql in /tmp/*.sql: mysql -u linenb_app -p$APP_PW linenb < $sql
   │     │
   │     │ d) SHOW TABLES; (검증)
   │     │
   │     │ e) rm /tmp/*.sql
```

`triggers` 블록의 `migrations_hash`(파일들 sha256 결합)가 바뀌면 다음 apply에서 다시 실행됩니다. 즉 `backend/migrations/000X_xxx.sql` 추가 후 `terraform apply`만 하면 자동으로 새 마이그레이션이 적용됩니다.

### 4.5 S3 + CloudFront (OAC)

```
s3:CreateBucket linenb-prod-web-<account-id>
s3:PutPublicAccessBlock (All True — 퍼블릭 차단)

cloudfront:CreateOriginAccessControl
  ├─ Name = linenb-prod-oac
  ├─ SigningProtocol = sigv4
  ├─ SigningBehavior = always
  └─ OriginType = s3

cloudfront:CreateDistribution
  ├─ Origins[0]:
  │   ├─ DomainName = <bucket>.s3.<region>.amazonaws.com
  │   └─ OriginAccessControlId = <OAC id>
  ├─ DefaultCacheBehavior:
  │   ├─ CachePolicyId = 658327ea-… (AWS Managed CachingOptimized)
  │   ├─ OriginRequestPolicyId = 88a5eaf4-… (CORS-S3Origin)
  │   └─ ViewerProtocolPolicy = redirect-to-https
  ├─ CustomErrorResponses:
  │   ├─ 403 → /index.html (200)   ← SPA fallback
  │   └─ 404 → /index.html (200)   ← SPA fallback
  └─ ViewerCertificate: CloudFrontDefaultCertificate

s3:PutBucketPolicy
  Statement: Effect=Allow, Principal=cloudfront.amazonaws.com,
             Condition: SourceArn = <distribution arn>
```

`wait_for_deployment = false` 덕분에 `terraform apply`는 distribution이 `InProgress`인 상태로 바로 반환됩니다. 전역 에지 배포 완료까지 5~10분 추가 소요(콘솔에서 `Deployed`로 표시되면 끝).

### 4.6 `../config.env` 자동 생성

```
local_sensitive_file.config_env[0]
  filename = "<module>/../config.env"     # impl/infra/config.env
  content  = (40여 줄의 export 문 heredoc — outputs.tf의 locals.config_env_content)
  file_permission = "0600"
```

이 파일이 만들어지면 후속 `deploy-backend.sh` / `deploy-frontend.sh`가 `infra/_lib.sh`의 `load_config`로 그대로 source해서 사용 가능. **Terraform과 bash 배포가 같은 설정 파일을 공유**하는 핵심.

## 5. `terraform apply` 종료 후 상태

```
terraform.tfstate         ← 모든 리소스 ID / 시크릿 평문(!) 포함
.terraform/               ← provider 캐시
../config.env             ← deploy-*.sh가 source할 환경변수 (0600)
~/.ssh/linenb-key.pem     ← EC2 SSH 키 (0600)
```

`terraform output -raw frontend_url` / `api_domain` / `ssh_command` 으로 핵심 정보 즉시 확인 가능.

## 6. 재적용 시 동작 (idempotency)

같은 `terraform apply`를 한 번 더 실행하면:

- 모든 data 블록 다시 조회 (실시간 AWS 상태와 비교)
- 변경 없는 리소스: `No changes. Your infrastructure matches the configuration.`
- 마이그레이션 SQL 파일 1개 추가했다면: `null_resource.db_setup`의 `migrations_hash` 트리거가 바뀌어 → **그 자원만 destroy + create** (= SSH로 다시 들어가 새 SQL 적용)
- EC2 자체는 `lifecycle.ignore_changes = [ami]` 덕분에 SSM AMI가 더 최신 버전을 출력해도 다시 만들지 않음

## 7. 흔한 실패 시나리오

| 증상 | 원인 | 조치 |
|---|---|---|
| `data.aws_eip.existing` 0개 결과 | `existing_eip_public_ip` 오타 또는 다른 계정 소유 | tfvars 재확인 |
| `null_resource.db_setup` SSH timeout | UserData가 mariadb105 설치 전 | 5분 더 기다리거나 콘솔에서 `/var/log/linenb-bootstrap.log` 확인 |
| `null_resource.db_setup` RDS 연결 실패 | RDS SG에 EC2 SG 인바운드가 아직 반영 안 됨 | retry — 같은 apply 다시 실행 |
| Caddy 다운로드 실패 | GitHub releases rate limit / 일시 장애 | UserData 재실행 (인스턴스 reboot) |
| CloudFront 정책 거부 | 버킷 정책의 SourceArn이 distribution ARN과 불일치 | apply가 알아서 정확한 ARN을 넣지만, 수동 수정한 경우 발생. `taint` 후 재생성 |

## 8. destroy 동작

`terraform destroy`는 DAG 역순으로:

1. CloudFront distribution disable → deployed → delete (~15분)
2. S3 버킷 비우기 + 삭제 (`force_destroy = true`)
3. RDS SG 인바운드 룰 회수, EC2 SG 인바운드 회수, EC2 SG 삭제
4. EIP **association만** 풀고 EIP 자체는 보존 (data 소스라 destroy 안 함)
5. EC2 인스턴스 종료 → EBS 삭제
6. 키페어 삭제 + 로컬 .pem 삭제
7. `../config.env` 삭제

**RDS의 linenb DB와 linenb_app 사용자는 자동 회수되지 않습니다** — destroy provisioner가 placeholder만 출력. 수동 회수:

```bash
ssh -i ~/.ssh/linenb-key.pem ec2-user@<EIP>     # 인스턴스가 살아있을 때
mysql -h <RDS> -u admin -p
> DROP DATABASE linenb;
> DROP USER 'linenb_app'@'%';
```

또는 RDS 콘솔에서 같은 SQL을 RDS 마스터로 직접 실행. 정리하지 않아도 디스크 사용량만 점유할 뿐 추가 비용은 없음.
