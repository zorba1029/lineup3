# 라인이웃 AWS 배포 상세 가이드

실제 운영 중인 라인이웃(linenb) 서비스가 AWS에 어떻게 배포되었는지 단계별로 기록한 문서. 시행착오를 거쳐 동작이 검증된 상태의 흐름을 기준으로 작성.

## 최종 토폴로지

```
                              [팀원 브라우저]
                                    │
                ┌───────────────────┼────────────────────┐
                │                   │                    │
   https://zorbahouse.duckdns.org   │   https://dxxxx.cloudfront.net
                │                                        │
        ┌───────▼────────┐                       ┌───────▼────────┐
        │   EC2 t3.micro │                       │   CloudFront   │
        │   (linenb-     │                       │   + S3 (OAC)   │
        │    prod-api)   │                       │                │
        │  ┌──────────┐  │                       │   SPA fallback │
        │  │  Caddy   │  │  ◄─ Let's Encrypt     │   403/404 →    │
        │  │ :80/:443 │  │     자동 발급/갱신       │   /index.html  │
        │  └─────┬────┘  │                       │                │
        │   :127.0.0.1   │                       └────────────────┘
        │        │ :8080 │
        │  ┌─────▼────┐  │
        │  │ axum     │  │
        │  │ (systemd)│  │
        │  └─────┬────┘  │
        └────────┼───────┘
                 │ :3306 (VPC 내부, SG 룰로만 허용)
        ┌────────▼────────────────┐
        │  RDS MySQL 8 (shopping- │
        │  list와 공유, 안에 두      │
        │  개의 DB)                │
        │   • shopping_list       │
        │   • linenb              │
        └─────────────────────────┘
```

EIP는 shopping-list가 갖고 있던 것을 그대로 재활용 → `zorbahouse.duckdns.org`가 같은 IP를 가리키므로 DNS 갱신 없이 백엔드 인스턴스만 새 것으로 교체된 형태.

## 문서 구성

| # | 파일 | 다루는 내용 |
|---|---|---|
| 1 | [`01-terraform-flow.md`](./01-terraform-flow.md) | `terraform apply`가 호출하는 AWS API와 dependency DAG. 인프라(EC2/SG/S3/CF) + DB 마이그레이션까지 한 사이클. |
| 2 | [`02-deploy-backend-flow.md`](./02-deploy-backend-flow.md) | `deploy-backend.sh`의 5개 단계 — Docker 빌드 → SSH 부트스트랩 → 바이너리 원자 교체 → 헬스체크. |
| 3 | [`03-deploy-frontend-flow.md`](./03-deploy-frontend-flow.md) | `deploy-frontend.sh`의 3개 단계 — vite 빌드 → S3 sync(캐시 헤더 분리) → CloudFront invalidation. |

## 처음 한 번 실행 순서

```bash
cd impl/infra/terraform
cp terraform.tfvars.example terraform.tfvars
$EDITOR terraform.tfvars                   # IDs/이메일/EIP 채우기
export TF_VAR_rds_root_password='...'      # 시크릿
export TF_VAR_duckdns_token='...'

terraform init                              # 1번
terraform plan -out tfplan                  # 변경 미리보기
terraform apply tfplan                      # ① 인프라 + config.env 생성

cd ../..                                    # impl/
./deploy-backend.sh --bootstrap             # ② 백엔드 (최초만 --bootstrap)
./deploy-frontend.sh                        # ③ 프론트엔드
```

이후 코드 변경 시:

```bash
./deploy-backend.sh                         # 빌드 + 교체 + restart (1~2분)
./deploy-frontend.sh                        # vite build + S3 sync (~30초)
```

## 시행착오에서 얻은 교훈 (요약)

이 배포가 처음 만든 설계와 다른 부분 — 모두 실제로 부딪혀 본 결과입니다.

1. **musl 정적 빌드 포기 → glibc 동적 (amazonlinux:2023 베이스)**
   `idna_adapter` 같은 transitive dep이 edition2024를 요구해 alpine 베이스(musl)로는 빌드 불가. EC2와 동일한 amazonlinux:2023 컨테이너로 빌드해 glibc 버전 호환 보장. → `infra/backend/build-musl.sh` 참조 (이름은 musl이지만 내용은 gnu).

2. **Caddy COPR 저장소 미지원 → 공식 release tarball 직접 설치**
   AL2023이 `@caddy/caddy` COPR 리포지터리에서 제외됨. `userdata.sh.tftpl`이 GitHub Releases에서 `caddy_X.X.X_linux_amd64.tar.gz`를 받아 `/usr/bin/caddy`로 설치하고, dist 리포에서 systemd unit도 가져옵니다.

3. **RDS publicly_accessible=false → 로컬 직접 마이그레이션 불가**
   shopping-list RDS가 프라이빗이라 로컬에서 `mysql -h <endpoint>` 시도가 막힘. Terraform `null_resource.db_setup`을 SSH 베스천 패턴으로 변경 — 새로 만든 EC2에 SSH → 그 EC2의 mysql 클라이언트로 RDS에 접속해 `CREATE DATABASE` + 마이그레이션 실행.

4. **EIP는 새로 만들지 않고 shopping-list 것을 이관**
   `aws_eip_association` + `allow_reassociation = true` 패턴. `data.aws_eip.existing`이 기존 EIP를 참조하고 Terraform이 lineup EC2에 atomic하게 옮겨붙임. 결과적으로 `zorbahouse.duckdns.org`의 DNS 레코드는 그대로, 가리키는 인스턴스만 교체됨.

5. **결과적으로 남은 정리 작업: shopping-list EC2 + (옛 EIP가 새 IP면 옛 IP의 EIP)**
   EIP 이관 후 shopping-list EC2는 퍼블릭 IP 없이 떠 있는 상태. EBS/EC2 시간당 비용 발생 중이므로 수동 회수 필요. (별도 cleanup 절차는 운영 매뉴얼 참조)

상세 흐름은 각 단계 문서에서.
