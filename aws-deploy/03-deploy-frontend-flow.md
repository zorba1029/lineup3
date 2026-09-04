# 03 · `deploy-frontend.sh`가 실제로 하는 일 (단계별)

`impl/deploy-frontend.sh`는 React/Vite 프론트엔드를 빌드해 S3로 올리고 CloudFront 캐시를 비우는 단일 스크립트.

## 0. 사전 조건

- `terraform apply` 완료 — S3 버킷 + CloudFront distribution 존재
- `impl/infra/config.env` 가 존재 (`S3_BUCKET`, `CF_DISTRIBUTION_ID`, `API_DOMAIN`, `CF_DOMAIN`)
- 로컬에 `pnpm`, `node`, `aws` 명령
- AWS CLI 자격: 해당 S3 버킷과 CloudFront에 PutObject/CreateInvalidation 권한

## 1. 스크립트 인자

```
./deploy-frontend.sh                   # 빌드 → S3 sync → CF invalidate (일반)
./deploy-frontend.sh --skip-build      # frontend/dist 가 있으면 그것을 그대로
./deploy-frontend.sh --skip-invalidate # CF 캐시 무효화 생략 (S3만 갱신)
```

## 2. 시작 시점 — config 로드 & 체크

```bash
source impl/infra/_lib.sh
load_config
require_cmd aws pnpm node

[[ -n "$S3_BUCKET"          ]] || die ...
[[ -n "$CF_DISTRIBUTION_ID" ]] || die ...
[[ -n "$API_DOMAIN"         ]] || die ...
```

가져오는 핵심 값:

```
S3_BUCKET            = linenb-prod-web-<account-id>
CF_DISTRIBUTION_ID   = E1XXXXXXXXXXXX
CF_DOMAIN            = dxxxxxxxxxxxxx.cloudfront.net
API_DOMAIN           = zorbahouse.duckdns.org
VITE_POLL_INTERVAL_MS = 5000  (옵션)
```

## 3. 단계 [1] — Vite 빌드

### 3.1 의존성 설치

```bash
cd impl/frontend
pnpm install --frozen-lockfile
```

`pnpm-lock.yaml`을 따라 정확히 동일한 버전의 패키지를 설치. CI에서도 빌드 결과 재현성 보장.

설치되는 핵심:

```
react / react-dom               18.x  (peer)
react-router-dom                6.x
@tanstack/react-query           5.x
zustand                         4.x
react-hook-form + zod
tailwindcss + postcss + autoprefixer
vite + @vitejs/plugin-react     5.x
typescript                      5.x
```

### 3.2 빌드 환경변수 주입

```bash
VITE_API_BASE="https://${API_DOMAIN}/api/v1" \
VITE_POLL_INTERVAL_MS="${VITE_POLL_INTERVAL_MS:-5000}" \
pnpm build
```

Vite는 `VITE_*` 프리픽스 환경변수만 클라이언트 번들에 정적 치환합니다. 즉:

- `src/lib/api.ts`의 `const API_BASE = import.meta.env.VITE_API_BASE ?? '/api/v1';`
- 빌드 시점에 `const API_BASE = "https://zorbahouse.duckdns.org/api/v1" ?? "/api/v1";`로 **컴파일됨**.

런타임에 도메인을 바꾸려면 다시 빌드해야 합니다. 이게 PoC에선 단점이지만, CDN으로 정적 자산 캐싱하는 장점과 트레이드오프.

### 3.3 `pnpm build`의 두 단계

`package.json`의 `"build": "tsc -b && vite build"`:

1. **`tsc -b`** — TypeScript composite build:
   - `tsconfig.json` (앱) + `tsconfig.node.json` (vite.config.ts)
   - 타입 에러 1건이라도 있으면 빌드 중단
   - `*.tsbuildinfo` 캐시로 2회차부터 빠름

2. **`vite build`**:
   - esbuild로 TS/JSX 트랜스파일
   - rollup으로 번들링 + 코드 분할
   - tailwind PostCSS plugin이 사용된 클래스만 추출
   - 출력: `frontend/dist/`

### 3.4 빌드 산출물 구조

```
frontend/dist/
├── index.html                 (~1KB, <script src=/assets/index-XXXX.js> 포함)
├── assets/
│   ├── index-<hash>.js        (~200KB gzipped) 메인 번들
│   ├── index-<hash>.css       (~10KB gzipped) tailwind 추출 결과
│   └── (필요 시) chunk-<hash>.js  코드 분할 결과
└── vite.svg                   (파비콘)
```

`assets/*.<hash>.{js,css}`의 hash는 **콘텐츠 기반**이라 코드가 바뀌면 파일명도 바뀝니다. → 캐시 무효화 자동 (다음 절 참조).

## 4. 단계 [2] — S3 sync (3개의 호출)

캐시 헤더 전략이 가장 중요한 부분. **assets/와 그 외를 분리**해서 cache-control을 다르게 줍니다.

### 4.1 호출 ①: `assets/` — 1년 immutable

```bash
aws s3 sync $DIST_DIR/assets s3://$S3_BUCKET/assets \
  --delete \
  --cache-control "public, max-age=31536000, immutable" \
  --exclude "*.html"
```

| 옵션 | 동작 |
|---|---|
| `--delete` | S3에만 있는 파일은 삭제 (옛 hash 파일 정리) |
| `max-age=31536000` | 1년 (=365일) |
| `immutable` | 브라우저에 "이 파일 절대 안 바뀜" 알림 → revalidation 요청도 생략 |

**왜 안전한가**: 파일명에 콘텐츠 hash가 들어가서 내용이 바뀌면 파일명도 바뀜. 따라서 같은 URL = 같은 내용이 영원히 보장됨.

### 4.2 호출 ②: 루트 (assets/ 제외) — 짧은 캐시

```bash
aws s3 sync $DIST_DIR s3://$S3_BUCKET/ \
  --delete \
  --exclude "assets/*" \
  --cache-control "public, max-age=60, must-revalidate"
```

- `vite.svg`, 폰트, 기타 정적 파일 등
- 60초 캐시 후 재검증 → 빠른 반영

### 4.3 호출 ③: `index.html` — no-cache 강제

```bash
aws s3 cp $DIST_DIR/index.html s3://$S3_BUCKET/index.html \
  --cache-control "no-cache, no-store, must-revalidate" \
  --content-type "text/html; charset=utf-8"
```

**핵심**: `index.html`은 항상 최신이어야 합니다. 새 배포 시 이 파일이 새 `<script src=/assets/index-NEW.js>`를 가리키게 되므로.

- `no-cache, no-store, must-revalidate`: 브라우저가 매번 서버(CloudFront)에 요청
- CloudFront도 `index.html`에 대해선 캐시 짧게 유지 (sync 호출 ②의 정책이 적용됨)
- 그리고 다음 단계의 CloudFront invalidation으로 CF 캐시도 즉시 비움

### 4.4 sync가 실제로 호출하는 S3 API

```
PUT s3:HeadBucket            (시작 시 1회)
GET s3:ListObjectsV2         (어떤 파일이 있는지 비교)
PUT s3:PutObject × N         (변경/신규 파일만 업로드)
DEL s3:DeleteObject × M      (--delete로 인한 제거)
```

`PutObject`는 콘텐츠 hash가 같으면 스킵 (`ETag` 비교). 변경된 파일만 업로드되므로 보통 5~10개 파일만.

### 4.5 S3 정책 — 누가 읽을 수 있나

`terraform apply` 시 생성된 버킷 정책:

```json
{
  "Statement": [{
    "Effect": "Allow",
    "Principal": { "Service": "cloudfront.amazonaws.com" },
    "Action": "s3:GetObject",
    "Resource": "arn:aws:s3:::linenb-prod-web-XXX/*",
    "Condition": {
      "StringEquals": {
        "AWS:SourceArn": "arn:aws:cloudfront::XXX:distribution/E1..."
      }
    }
  }]
}
```

→ **이 CloudFront distribution만 S3 객체를 GetObject** 가능. 다른 누구도 (다른 CF, 직접 S3 URL, AWS 외부) 접근 불가. 이게 OAC(Origin Access Control)의 본질.

## 5. 단계 [3] — CloudFront invalidation

```bash
INV_ID=$(aws cloudfront create-invalidation \
  --distribution-id $CF_DISTRIBUTION_ID \
  --paths "/*")
```

호출되는 API: `cloudfront:CreateInvalidation`.

### 5.1 왜 필요한가

CloudFront는 엣지 로케이션에 응답을 캐시합니다. `index.html`은 `no-cache`라도, `assets/*`는 1년 캐시. 새 배포에서 파일 hash가 바뀌면 새 URL이므로 캐시 미스 → S3에서 가져옴. 하지만 **`index.html` 자체는 같은 URL**이라 엣지 캐시에 옛 버전이 남아 있을 수 있음.

`paths "/*"`는 모든 객체의 캐시를 무효화. 다음 요청은 무조건 S3에 다시 묻습니다 (그 응답으로 다시 캐싱됨).

### 5.2 비용

CloudFront invalidation은 **월 1000개 경로까지 무료**. 우리는 한 번에 `/*` 1개만 요청하므로 사실상 무료 (`/*`는 1개의 path로 카운팅).

### 5.3 시간

invalidation은 비동기. AWS가 모든 엣지 로케이션에 전파하는 데 1~3분.

```bash
# 진행 상태 확인 (필요하면)
aws cloudfront get-invalidation \
  --distribution-id $CF_DISTRIBUTION_ID \
  --id $INV_ID \
  --query 'Invalidation.Status'    # "InProgress" → "Completed"
```

## 6. 단계 [end] — 종료 출력

```
────────────────────────────────────────────────────────────────────────
 프론트엔드 배포 완료.
   URL    : https://dxxxxxxxxxxxxx.cloudfront.net/
   API    : https://zorbahouse.duckdns.org/api/v1/
   S3     : s3://linenb-prod-web-XXX/

 팀원 공유: 위 URL을 그대로 전달하시면 됩니다.
 시드 계정: hong/kim/lee/park (모두 1234, 같은 라인이라 서로 보임)
────────────────────────────────────────────────────────────────────────
```

## 7. 전체 타이밍 (실측)

| 단계 | 시간 (첫 실행 / 2회차) |
|---|---|
| [1.1] pnpm install | 30~60초 / <5초 (캐시) |
| [1.2~3] tsc + vite build | 10~20초 / 5~10초 |
| [2.1] S3 sync assets | 5초 |
| [2.2] S3 sync 루트 | 2초 |
| [2.3] S3 cp index.html | 1초 |
| [3] CF invalidation 요청 | 1초 (실제 전파는 1~3분 백그라운드) |
| **합계** | **첫 배포 ~1분 / 2회차 ~30초** |

## 8. 자주 마주치는 이슈

### 빌드 산출물에서 API 호출이 `localhost`로 감

`VITE_API_BASE` 환경변수가 빌드 시점에 안 들어감. 확인:

```bash
grep -o 'VITE_API_BASE[^"]*"[^"]*"' frontend/dist/assets/index-*.js | head
```

원인: 직접 `pnpm build`로 실행하면 env가 빠짐. 항상 `deploy-frontend.sh`를 통해서 빌드하거나 명시적으로 env를 줘야 함.

### 새 배포가 반영 안 됨 (옛 화면이 보임)

원인 후보:
1. **CloudFront 캐시**: invalidation이 아직 안 끝남 → 5분 더 기다리거나 다른 브라우저/시크릿창에서 확인
2. **브라우저 캐시**: 사용자 측 캐시. Cmd+Shift+R (강제 새로고침)
3. **Service Worker**: PWA 설정이 있다면. 현재 코드엔 없음

확인:

```bash
curl -I https://$CF_DOMAIN/index.html
# X-Cache: Hit from cloudfront         ← 캐시에서 옴 (옛 버전 가능)
# X-Cache: Miss from cloudfront        ← 오리진에서 새로 가져옴

aws cloudfront get-invalidation --distribution-id $CF_DISTRIBUTION_ID --id $INV_ID
```

### CORS 에러 (브라우저 콘솔에 `blocked by CORS policy`)

원인: 백엔드 Caddy의 CORS 응답이 `https://<CF_DOMAIN>`이 아닌 다른 값으로 설정됨.

확인:

```bash
curl -i -X OPTIONS https://zorbahouse.duckdns.org/api/v1/auth/login \
  -H "Origin: https://dxxxx.cloudfront.net" \
  -H "Access-Control-Request-Method: POST"
```

응답에 `Access-Control-Allow-Origin: https://dxxxx.cloudfront.net` 가 있어야 함. 없다면 `config.env`의 `BACKEND_CORS_ORIGIN` 값이 올바른지 확인 후:

```bash
./deploy-backend.sh --bootstrap --skip-build
```

(Caddyfile 재생성 + caddy 재시작)

### S3 403 Forbidden

`https://<bucket>.s3.amazonaws.com/index.html`로 직접 접근하면 403이 정상 — OAC라 CloudFront 경유만 허용.

`https://<CF_DOMAIN>/`에서 403이 나오면 버킷 정책의 `SourceArn`이 현재 CloudFront distribution과 일치하는지 확인:

```bash
aws s3api get-bucket-policy --bucket $S3_BUCKET --query Policy --output text | jq
```

## 9. 핵심 설계 결정

- **정적 자산 1년 immutable, index.html no-cache**: 파일명 hash와 결합해 즉시 반영 + 최대 캐시 효과.
- **assets/와 루트를 두 번에 나눠 sync**: 헤더 정책이 다르므로 한 호출로 못 함.
- **OAC + private 버킷**: S3 URL 직접 노출 안 됨. 모든 트래픽이 CloudFront → 로그/WAF/지오제한 모두 한 곳에서 관리 가능.
- **invalidation `/*` 일괄**: PoC라 단순. 운영에선 `index.html`만 명시적으로 하면 비용/시간 절약 가능 (assets/는 hash 덕에 자동 무효화).
- **CloudFront 기본 인증서**: `*.cloudfront.net` 도메인 그대로 사용. 커스텀 도메인을 붙이려면 us-east-1에 ACM 인증서 + DNS 검증 추가 필요 (현재 단계에선 불필요).

## 10. 다음 발전 방향

PoC를 넘어 운영 단계로 갈 때 고려할 것들:

1. **커스텀 도메인 + ACM (us-east-1)**: `app.zorbahouse.duckdns.org`처럼 의미 있는 도메인. DuckDNS는 TXT 레코드 미지원이라 DNS 검증이 어려움. 그 시점엔 Route53 + 도메인 등록 권장.
2. **CI에서 자동 배포**: GitHub Actions에서 `main` push 시 `deploy-frontend.sh` 자동 실행. OIDC + AWS IAM Role로 시크릿 없이.
3. **Source Maps + Sentry**: production 번들에 source map 생성하고 Sentry에 업로드.
4. **CloudFront Functions / Lambda@Edge**: 헤더 변조, A/B 테스트, geo-routing 등.
