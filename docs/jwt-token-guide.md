# JWT 완전 가이드 — 원리부터 실전 설계까지

**대상 독자**: JWT 기반 인증을 직접 설계·구현·리뷰하는 개발자.
**예제 코드베이스**: 라인이웃 lineup2 (Rust axum + Redis, M7 인증 구현) — 일반 원리를 먼저 설명하고, 실전 매핑은 §8에 모아둔다.

| 버전 | 날짜 | 변경 |
|---|---|---|
| 0.1 | 2026-07-22 | 최초 작성 (개념 + 시퀀스 다이어그램 통합) |

---

## 0. 이 문서를 읽는 법 — 두 개의 축

JWT 설명이 산만해지는 근본 원인은, 성격이 전혀 다른 두 질문을 섞어서 다루기 때문이다.

| | 축 A: **무결성** | 축 B: **상태** |
|---|---|---|
| 질문 | "이 토큰이 진짜 우리가 발급한 것인가?" | "이 토큰이 **지금도** 유효한가?" |
| 도구 | 서명 (HMAC / RSA / ECDSA) | Stateless vs Stateful 설계 |
| 판정 근거 | 토큰 자체 (수학) | 서버의 기억 (또는 기억하지 않기로 한 결정) |
| 실패 모드 | 위조 | 폐기했는데 계속 살아있음 |
| 다루는 장 | §2, §3 | §4, §5, §6 |

**서명은 축 A만 해결한다.** 서명이 아무리 완벽해도 "이 토큰은 5분 전에 로그아웃되었다"는 사실은 절대 알려주지 못한다 — 그 정보는 토큰 안에 없기 때문이다.

축 A는 사실상 **풀린 문제**다 (HMAC-SHA256을 바르게 쓰면 끝난다). 실무에서 설계 판단이 필요한 것은 전부 축 B다. 이 문서에서 가장 중요한 장은 §4이다.

---

## 1. 기초 — 토큰 기반 인증이 풀려는 문제

### 1.1 인증(Authentication)과 인가(Authorization)

- **인증** — "너는 누구인가?" 로그인, 비밀번호 검증, 토큰 검증이 여기 속한다.
- **인가** — "너는 이것을 할 수 있는가?" 권한 검사, 리소스 소유권 검사가 여기 속한다.

HTTP는 무상태 프로토콜이라 요청 하나하나가 서로를 모른다. 그래서 "한 번 로그인한 사실을 이후 요청들이 어떻게 이어받는가"가 웹 인증의 근본 문제이고, 그 답이 크게 두 갈래다: **세션 방식**과 **토큰 방식**.

### 1.2 전통적 해법 — 세션 쿠키

서버가 로그인 사실을 **자기 쪽에 기억**하고, 클라이언트에게는 그 기억을 찾을 열쇠(세션 ID)만 준다.

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant S as 서버
    participant St as 세션 스토어<br/>(메모리/Redis/DB)

    B->>S: POST /login { id, pw }
    S->>St: 세션 생성: "abc123" → { user_id: 7 }
    S-->>B: Set-Cookie: sessionid=abc123 (httpOnly)
    Note over B: 브라우저가 쿠키 자동 보관·자동 전송

    B->>S: GET /orders (Cookie: sessionid=abc123)
    S->>St: lookup("abc123")
    St-->>S: { user_id: 7 }
    Note over S: 매 요청마다 스토어 왕복<br/>서버가 진실의 원천
    S-->>B: 200
```

특징을 정리하면:

- 세션 ID는 **의미 없는 난수**다. 발급한 서버(의 스토어)에 물어봐야만 뜻을 알 수 있다.
- 로그아웃 = 스토어에서 삭제. **즉시, 확실하게** 무효화된다.
- 서버가 상태를 가지므로 **Stateful**이다.

### 1.3 토큰 방식의 발상 전환

토큰 방식은 기억의 위치를 뒤집는다: 서버가 기억하는 대신, **클라이언트가 "서버가 서명한 증명서"를 들고 다닌다.** 서버는 기억을 뒤지는 게 아니라 증명서의 서명을 검증한다.

이 증명서의 표준 포맷이 **JWT(JSON Web Token, RFC 7519)** 이고, 그 안에 담긴 사용자 정보 조각들을 **클레임(claim)** 이라 부른다.

두 방식은 우열 관계가 아니라 **트레이드오프 관계**다. 어느 쪽이 맞는지는 §4에서 판정 기준과 함께 다룬다.

---

## 2. JWT의 구조

### 2.1 세 조각 — 그리고 가장 흔한 오해

JWT는 `헤더.페이로드.서명` 세 조각을 점(`.`)으로 이은 문자열이다.

```
eyJhbGciOiJIUzI1NiJ9 . eyJ1c2VyX2lkIjo3fQ . dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk
└──── 헤더 ────┘      └─── 페이로드 ───┘   └──────────── 서명 ────────────┘
   Base64URL 인코딩      Base64URL 인코딩         키 없이는 못 만듦
     누구나 읽음           누구나 읽음
```

앞 두 조각은 **Base64URL 인코딩일 뿐이다. 암호화가 아니다.** 누구나 1초 만에 디코딩해 읽을 수 있다:

```bash
# 토큰의 두 번째 조각을 디코딩 — 키 없이, 서버 없이
echo 'eyJ1c2VyX2lkIjo3LCJkb25nIjoiMTAx64+ZIn0' | base64 -d
# {"user_id":7,"dong":"101동"}
```

여기서 이 문서 전체에서 가장 중요한 경고가 나온다:

> **JWT 페이로드에 비밀을 넣지 마라.** 서명은 "이 내용을 아무도 **바꾸지** 못한다"를 보장하지, "이 내용을 아무도 **못 본다**"를 보장하지 않는다. 주민번호·전화번호·내부 권한 플래그를 페이로드에 넣는 사고가 "서명했으니 안전하겠지"라는 착각에서 나온다.

Base64URL은 표준 Base64에서 URL에 문제되는 문자를 바꾼 변형이다 (`+`→`-`, `/`→`_`, 패딩 `=` 제거). 토큰이 URL·헤더·쿠키 어디에 실려도 깨지지 않게 하기 위한 **표현 형식**일 뿐, 보안 장치가 아니다.

### 2.2 헤더와 페이로드(클레임)

**헤더**는 서명 방식을 기술한다:

```json
{ "alg": "HS256", "typ": "JWT" }
```

`alg`는 §3.6에서 보듯 **공격자가 조작할 수 있는 입력**이므로, 검증 시 절대 그대로 믿으면 안 된다.

**페이로드**는 클레임의 집합이다. RFC 7519가 예약해 둔 등록 클레임(registered claims)과, 애플리케이션이 정의하는 커스텀 클레임이 섞인다:

| 클레임 | 이름 | 의미 |
|---|---|---|
| `iss` | issuer | 발급자 |
| `sub` | subject | 토큰의 주체 (보통 user ID) |
| `aud` | audience | 수신 대상 (이 토큰을 받을 서비스) |
| `exp` | expiration | 만료 시각 (Unix epoch 초) — **사실상 필수** |
| `nbf` | not before | 이 시각 전에는 무효 |
| `iat` | issued at | 발급 시각 |
| `jti` | JWT ID | 토큰 고유 식별자 — 개별 무효화의 열쇠 |

lineup2의 실제 클레임은 다음과 같다 (`auth/jwt.rs`):

```rust
Claims { user_id, dong, line_no, kind, jti, sid, iat, exp }
```

- `user_id, dong, line_no` — 커스텀 클레임. 권한 격리 쿼리(`WHERE u.dong = ? AND u.line_no = ?`)의 입력이 된다. 매 요청 DB 조회 없이 쓸 수 있는 것이 **자기기술성(self-describing)** 의 이득이다.
- `kind` — `Access` | `Refresh` 구분. refresh 토큰을 access 자리에 끼워넣는 오용을 막는다 (§6 Case 2).
- `jti` — 토큰 개별 ID. 개별 무효화(denylist)의 키.
- `sid` — **세션 family ID.** rotation으로 jti가 계속 바뀌어도 sid는 유지된다. "이 기기의 로그인 세션"을 표현하고, 재사용 감지 시 family 전체 폐기의 단위가 된다.
- `jti`/`sid`는 **UUIDv7** — 앞부분이 타임스탬프라 시간순 정렬되어 디버깅과 키 지역성에 유리하다. 랜덤 엔트로피는 뒤쪽에 충분히 남아 추측 가능성은 문제되지 않는다.
- `iat`/`exp`는 같은 `now`에서 계산한다 — 두 값을 따로 구하면 드물게 어긋난다.

클레임 선정의 판단 기준은 §4.2에서 다시 나온다: **"이 값이 access TTL만큼 낡아도 되는가?"**

### 2.3 JWS와 JWE — "JWT"라는 말의 정확한 범위

우리가 흔히 JWT라 부르는 것은 정확히는 **JWS**(JSON Web Signature, RFC 7515) — 서명만 있고 내용은 공개인 형태다. 페이로드를 실제로 암호화하는 **JWE**(JSON Web Encryption, RFC 7516)가 따로 있으며 5조각 구조(`header.encrypted_key.iv.ciphertext.tag`)를 가진다.

실무에서 JWE를 쓸 일은 드물다 — **"비밀은 애초에 토큰에 넣지 않는다"** 가 훨씬 단순하고 안전하기 때문이다.

---

## 3. 서명 — 위조를 막는 수학

### 3.1 4단 구분: 인코딩 · 해싱 · 암호화 · 서명

이 네 가지의 혼동이 JWT 오해의 뿌리다.

| | 키 필요? | 되돌릴 수 있나 | 목적 | 예 |
|---|---|---|---|---|
| **인코딩** | ✗ | ✓ (누구나) | 표현 형식 변환 | Base64URL |
| **해싱** | ✗ | ✗ | 지문(fingerprint) | SHA-256 |
| **암호화** | ✓ | ✓ (키 소유자만) | 기밀성 — 못 **읽게** | AES-GCM |
| **MAC / 서명** | ✓ | ✗ | 무결성·인증 — 못 **바꾸게** | HMAC-SHA256, RSA-PSS |

흔한 설명 "서명은 헤더+페이로드를 키로 **암호화**한 것"은 틀렸다. 암호화는 가역 연산이고 목적이 기밀성이다. 서명은 **비가역 연산**이고 목적이 무결성이다:

```
암호화:  평문 --[E(key)]--> 암호문 --[D(key)]--> 평문    (되돌아감, 내용 숨김)
서명:    메시지 --[MAC(key)]--> 태그                     (되돌아가지 않음, 내용 안 숨김)
```

### 3.2 SHA-256 — 재료

**SHA-256**은 키가 없는 암호학적 해시 함수다. 임의 길이 입력을 항상 256비트(32바이트)로 압축한다.

암호학적 해시가 만족해야 하는 세 성질:

| 성질 | 의미 | 깨지면 |
|---|---|---|
| 역상 저항성 | 해시값 → 원본 복원 불가 | 비밀번호 해시가 뚫림 |
| 제2역상 저항성 | 주어진 m과 같은 해시를 갖는 m′ 찾기 불가 | **토큰 위조 가능** |
| 충돌 저항성 | 해시가 같은 임의의 (m, m′) 쌍 찾기 불가 | 서명 위조 가능 |

> ⚠️ **SHA-256 단독으로는 서명이 될 수 없다.** 키가 없으므로 **누구나 계산할 수 있기 때문이다.** 공격자가 페이로드를 고치고 `SHA256(새 페이로드)`를 붙이면 그대로 통과한다. 서명에는 반드시 "나만 계산할 수 있음"을 만드는 비밀 — 즉 키 — 이 필요하다. HMAC이 바로 이 "키 없는 해시 → 키 있는 인증자" 전환 장치다.

### 3.3 HMAC — 왜 "그냥 이어붙이면" 안 되는가

직관적인 첫 시도는 이것이다:

```
tag = SHA256(secret ‖ message)        // 키와 메시지를 이어붙여 해시
```

**SHA-256에서는 이것이 실제로 뚫린다.** 이유는 SHA-256의 내부 구조에 있다.

**길이 확장 공격 (Length Extension Attack)** — SHA-256은 Merkle–Damgård 구조다. 메시지를 블록 단위로 처리하며 내부 상태를 갱신하고, **마지막 내부 상태를 그대로 출력**한다:

```
IV --[블록1]--> 상태1 --[블록2]--> 상태2 --[블록3]--> 상태3 --> 출력(= 상태3)
                                                        ↑
                                        출력이 곧 내부 상태다!
```

즉 해시값을 아는 사람은 그 시점의 내부 상태를 아는 것이고, **secret을 몰라도 뒤에 내용을 이어붙여 계속 계산할 수 있다**:

```
공격자가 아는 것:   message,  tag = SHA256(secret ‖ message)
공격자가 모르는 것: secret (길이만 추측하면 됨)

공격자는 tag를 내부 상태로 되살려 이어서 돌린다:
  → SHA256(secret ‖ message ‖ padding ‖ "&admin=true") 의 유효한 tag 생성 가능 ✓
```

이론이 아니다 — **Flickr API가 2009년 정확히 이 방식으로 뚫렸다.**

**HMAC의 해법 — 이중 중첩** (RFC 2104):

```
HMAC(K, m) = H( (K′ ⊕ opad) ‖ H( (K′ ⊕ ipad) ‖ m ) )
                └── 바깥 해시 ──┘  └─── 안쪽 해시 ───┘

  K′    = 키를 블록 크기(SHA-256은 64바이트)에 맞춘 것
          (짧으면 0 패딩, 길면 먼저 해시)
  ipad  = 0x36 반복,  opad = 0x5c 반복
```

핵심은 **바깥 해시**다. 최종 출력이 "안쪽 해시 결과를 키와 함께 한 번 더 해시한 값"이 되므로, 출력은 더 이상 이어붙일 수 있는 내부 상태가 아니다 — 길이 확장이 원천 차단된다. `ipad`/`opad` XOR은 안쪽과 바깥쪽이 서로 다른 파생 키를 쓰게 만들기 위한 장치다.

> **교훈**: "키와 메시지를 합쳐 해시" 수준의 자작 구현은 금물이다. 반드시 검증된 HMAC 구현을 쓴다.

### 3.4 MAC vs 디지털 서명 — 부인방지

엄밀히 말하면 HMAC은 "서명"이 아니라 **MAC**(Message Authentication Code)이다. 차이는 실무 판단에 직결된다:

| | MAC (HMAC-SHA256) | 디지털 서명 (RSA/ECDSA) |
|---|---|---|
| 만드는 키 = 검증하는 키 | **같음** | 다름 |
| 검증자가 위조할 수 있나 | **✓ 가능** (같은 키를 아니까) | ✗ 불가 |
| 부인방지(non-repudiation) | **✗ 없음** | ✓ 있음 |

HMAC에서는 **검증할 수 있는 사람이면 누구나 만들 수도 있다.** 발급자와 검증자가 같은 서버라면 아무 문제가 없지만, 서로 다른 서비스·조직이라면 이 차이가 곧 비대칭키(§3.5)를 써야 하는 이유가 된다. JWT 명세가 이 둘을 뭉뚱그려 "Signature"라 부르는 바람에 생기는 혼동이다.

### 3.5 Secret Key vs Private Key — 정반대의 두 "비밀키"

한국어에서 "비밀키"와 "개인키"가 뒤섞이며 생기는 최악의 혼동. **완전히 다른 개념이다.**

```
┌─ 대칭키 (Symmetric) ─────────────────────────────────┐
│  Secret Key  =  공유 비밀키                          │
│  · 딱 하나. 서명도 이걸로, 검증도 이걸로.            │
│  · 검증을 맡기려면 반드시 이 키를 줘야 함            │
│  · 준 순간 그쪽도 "발급"이 가능해짐 → 신뢰 경계 확장 │
│  → HS256, HS384, HS512                               │
└──────────────────────────────────────────────────────┘

┌─ 비대칭키 (Asymmetric) ──────────────────────────────┐
│  Private Key (개인키)  =  서명 전용, 절대 배포 금지  │
│  Public Key  (공개키)  =  검증 전용, 공개해도 무방   │
│  · 공개키를 줘도 상대는 발급 못 함 ← 결정적 이점     │
│  → RS256, PS256, ES256, EdDSA                        │
└──────────────────────────────────────────────────────┘
```

> **Secret key는 "공유되는" 비밀이고, private key는 "결코 공유되지 않는" 비밀이다. 정반대 성질이다.**

`alg` 문자열의 의미 체계:

```
HS256 = HMAC + SHA-256                 → 대칭 secret key
RS256 = RSASSA-PKCS1-v1_5 + SHA-256    → RSA private/public key
PS256 = RSASSA-PSS + SHA-256           → RSA의 현대적 권장형
ES256 = ECDSA(P-256) + SHA-256         → 서명 짧고 빠름
EdDSA = Ed25519                        → 최신 권장
none  = 서명 없음                      → 절대 허용 금지 ⚠️ (§3.6)
```

**선택 기준**:

| 상황 | 선택 | 이유 |
|---|---|---|
| 발급자 = 검증자 (모놀리식) | **HS256** | 단순, 빠름(비대칭 대비 수십~수백 배), 키 배포 문제 없음 |
| 여러 마이크로서비스가 검증 | **RS256 / ES256** | 각 서비스에 공개키만 배포. 서비스 하나가 뚫려도 발급은 불가 |
| 외부 조직에 검증 위임 | **RS256 / ES256** | 필수 (부인방지 포함) |
| OAuth/OIDC 공급자 | **RS256** | JWKS 엔드포인트로 공개키 배포가 표준 |

lineup2가 HS256인 이유: axum 서버 하나가 발급하고 같은 서버가 검증한다. 신뢰 경계가 프로세스 하나 안에 닫혀 있으므로 비대칭키의 이점이 쓸모없고 HMAC의 속도만 이득이다. 단, 인증 서버를 분리하는 순간 RS256으로 가야 한다 — HS256을 유지하면 모든 서비스에 발급 권한을 나눠주는 셈이 된다.

**키 길이** — RFC 7518 §3.2는 HMAC 키가 해시 출력 길이 이상일 것을 요구한다. HS256이면 **최소 256비트 = 32바이트**:

```bash
# ✗ 위험 — 짧고 엔트로피 낮음. 오프라인 무차별 대입으로 복원된다
JWT_SECRET=secret123

# ✓ 안전
openssl rand -base64 32
```

토큰은 공격자 손에 있고 검증은 오프라인으로 무제한 시도할 수 있다 — rate limit이 없는 공격면이므로 약한 시크릿은 반드시 뚫린다.

### 3.6 서명 생성·검증 절차와 2대 함정

**생성 절차** (RFC 7515):

```
1) 헤더 JSON        {"alg":"HS256","typ":"JWT"}
2) 페이로드 JSON    {"user_id":7,"jti":"...","exp":1737...}
3) 각각 Base64URL 인코딩 → h, p
4) 서명 입력 구성:  signingInput = ASCII(h + "." + p)   ← 점(.) 포함
5) mac = HMAC-SHA256(secretKey, signingInput)           ← 32바이트 원시 값
6) JWT = h + "." + p + "." + Base64URL(mac)
```

**검증은 "복호화"가 아니라 "재계산 후 비교"다**:

```rust
// 개념적 검증 절차
let (h, p, s) = token.split('.');

// ① alg는 토큰에서 읽지 말고 서버가 기대하는 값으로 고정 (아래 함정)
// ② 같은 입력으로 다시 계산
let expected = hmac_sha256(secret, format!("{h}.{p}"));

// ③ 상수 시간 비교 — 일반 == 비교는 타이밍 공격 표면
if !constant_time_eq(expected, base64url_decode(s)) { reject(); }

// ④ 그 다음에야 클레임 검증: exp, nbf, iss, aud ...
```

**함정 ① — `alg: none`**: JWT 명세에는 서명 없는 `"alg":"none"`이 존재한다. 라이브러리가 헤더의 `alg`를 그대로 믿으면 `{"alg":"none"}.{"role":"admin"}.` 같은 무서명 토큰이 통과한다. 2015년 다수의 주요 JWT 라이브러리가 실제로 이렇게 뚫렸다.

**함정 ② — 알고리즘 혼동 (RS256 → HS256 다운그레이드)**: RS256 서버에서 공격자가 `alg`를 `HS256`으로 바꾸고 **공개키를 HMAC 시크릿 삼아** 서명한다. 서버가 "alg가 HS256이네" 하고 자기 공개키를 HMAC 키로 검증에 쓰면 — 공개된 키로 유효한 토큰이 위조된다.

> 두 함정의 공통 교훈: **`alg`는 공격자가 통제하는 입력이다. 검증 알고리즘은 서버가 결정해야지, 토큰이 결정하게 두면 안 된다.**

lineup2는 `jsonwebtoken` 크레이트의 `Validation { algorithms: [HS256] }` 명시 지정 API를 쓰므로 구조적으로 안전하다.

---

## 4. Stateless vs Stateful — 설계의 축

이 장이 이 문서의 중심이다. 서명(§3)이 "풀린 문제"라면, 여기부터는 **설계 판단**의 영역이다.

### 4.1 정의를 정확히

Stateless는 원래 REST의 제약 조건이다(Roy Fielding): *각 요청은 그 요청을 이해하는 데 필요한 모든 정보를 스스로 담아야 하며, 서버는 요청 간에 클라이언트 컨텍스트를 저장하지 않는다.* 인증에 한정하면:

> **서버가 "누가 로그인해 있는지"를 기억하지 않는다.**

기억하지 않는데 어떻게 아는가 — 클라이언트가 증명을 들고 오게 한다:

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant S as 서버

    B->>S: POST /login { id, pw }
    Note over S: 검증 후 JWT 발급<br/>{ user_id: 7, exp: +15m } + 서명
    S-->>B: 200 { token }

    B->>S: GET /orders<br/>Authorization: Bearer JWT
    Note over S: 서명 재계산·비교 + exp 검사<br/>스토어 조회 없음 — CPU 연산만
    S-->>B: 200
    Note over B,S: 서버는 아무것도 기억하지 않는다<br/>상태는 토큰(클라이언트 쪽)에 있다
```

§1.2의 세션 다이어그램과 나란히 보면 차이가 명확하다: 세션은 서버가 **자기 기억을 뒤지고**, JWT는 클라이언트가 **증거를 제출한다**.

> **Stateless의 본질은 "저장하지 않음"이 아니라 "저장 책임을 클라이언트로 이관함"이다.** 상태가 사라진 게 아니라 위치가 옮겨간 것이다 — 서버 메모리에서 네트워크 위로. 이 한 문장이 이후 모든 트레이드오프를 설명한다.

### 4.2 이관의 대가 — 3가지

상태를 클라이언트에 넘겼으므로, 서버가 그 상태에 대해 할 수 있는 일이 사라진다.

**대가 ① — 취소 불가 (가장 치명적)**

> 서버가 아무것도 기억하지 않기로 했다면, **"이 토큰은 이제 무효"라는 사실도 기억할 곳이 없다.**

로그아웃, 계정 정지, 비밀번호 변경, 기기 분실 — 전부 "서버가 마음을 바꾸는" 행위인데, 순수 stateless 서버는 마음을 담을 그릇이 없다. 이것은 구현을 잘하면 해결되는 문제가 아니라 **정의상의 귀결**이다:

> **취소 가능성과 무상태성은 동시에 가질 수 없다.** 즉시 취소를 원하는 순간, 어떤 형태로든 서버는 무언가를 기억해야 한다.

**대가 ② — 낡은 클레임 (Stale Claims)**

토큰의 클레임은 **발급 시점(iat)의 스냅샷**이다. 발급 후 사실이 바뀌어도 토큰은 모른다:

```
10:00  로그인. 토큰에 dong=101동, line_no=01 각인
10:05  관리자가 이 유저를 202동으로 이전
10:06  유저가 API 호출 → 토큰은 여전히 "101동"이라 주장
       → 이사 간 유저가 옛 라인 글을 계속 본다 (최대 access TTL만큼)
```

클레임 선정 기준이 여기서 나온다: **"이 값이 access TTL(예: 15분)만큼 낡아도 되는가?"** 되면 클레임에 넣고, 안 되면 매 요청 DB에서 읽어야 한다. 라인 정보는 거의 안 바뀌므로 클레임이 합리적이고, "계정 정지 여부" 같은 값을 클레임에 넣는 것은 잘못된 설계다.

**대가 ③ — 크기와 노출**

세션 ID는 32바이트지만 JWT는 보통 200~800바이트이고 **매 요청마다** 실려 간다. 클레임을 늘릴수록 대역폭이 늘고, 페이로드는 평문이므로 넣는 정보 하나하나가 노출 표면이다.

### 4.3 그래서 stateless로 무엇을 사는가 — 근거를 정확히

흔한 답 "확장성"은 부분적으로만 맞고, 오늘날엔 다소 낡은 논거다. 그 논거는 세션이 각 서버의 **로컬 메모리**에 있던 시절의 것이다 — 그때는 서버를 늘리면 sticky session이나 세션 복제가 필요했다. 하지만 **Redis 하나만 두면 세션도 아주 잘 확장된다.**

stateless의 진짜 이점은 이 셋이다:

| 이점 | 설명 |
|---|---|
| **인증 I/O 제거** | 검증이 CPU 연산뿐. 초당 수천 요청에서 저장소 왕복 0회 |
| **신뢰 경계 넘기** | 다른 서비스·도메인이 발급자에게 묻지 않고 검증 가능. **세션 ID로는 불가능** |
| **저장소 장애 격리** | 스토어가 죽어도 기존 토큰은 계속 동작 (순수 stateless 기준) |

두 번째가 JWT가 존재하는 근본 이유에 가깝다. 세션 ID는 의미 없는 난수라 발급 서버에 물어야만 뜻을 알지만, JWT는 자기기술적이라 서명만 검증하면 누구든 뜻을 안다. OAuth/OIDC가 JWT를 쓰는 이유가 정확히 이것이다.

> 역으로: **단일 서버 모놀리식이라면 이점 셋 중 둘이 무용지물이다.** "요즘 JWT 쓰니까 JWT" 식의 선택보다, 이 축으로 따져보면 세션 쿠키가 더 맞는 경우도 실제로 많다.

### 4.4 이분법이 아니라 스펙트럼

실무는 양 극단이 아니라 중간 어딘가에 있다:

```
완전 Stateless ◄─────────────────────────────────────────► 완전 Stateful

 ① 순수 JWT      ② JWT+denylist    ③ JWT+allowlist    ④ 세션 쿠키
 ─────────────   ───────────────   ────────────────   ─────────────
 저장: 없음       저장: 예외만       저장: 세션 전부     저장: 세션 전부
 조회: 0회        조회: 1회(대개 miss) 조회: 1회(항상 hit) 조회: 1회
 취소: ✗ 불가     취소: ✓ 즉시       취소: ✓ 즉시        취소: ✓ 즉시
 목록: ✗          목록: ✗            목록: ✓             목록: ✓
 장애 시: 정상    장애 시: 정책 결정   장애 시: 전면 중단   장애 시: 전면 중단
```

②와 ③의 차이가 설계의 핵심이다:

| | **Denylist (차단 목록)** | **Allowlist (허용 목록)** |
|---|---|---|
| 기본값 | **유효** — 명단에 있으면 거부 | **무효** — 명단에 있어야 통과 |
| 저장량 | 폐기된 것만 (보통 극소량) | 살아있는 세션 전부 |
| TTL | ≤ access TTL | = refresh TTL |
| 저장소 유실 시 | **폐기가 되살아남** (보안 실패) | **전원 로그아웃** (가용성 실패) |
| 실질 | JWT에 최소한의 상태 추가 | **사실상 세션과 동일** |

마지막 줄이 중요하다. **Allowlist 방식의 JWT는 "예쁘게 포장된 세션"이다.** 매 검증마다 저장소를 조회하므로 stateless의 이점이 사라진다. 그래도 쓸 이유는 있지만(클레임 자기기술성, 서명 검증에 의한 1차 필터링), "JWT를 쓰니까 stateless"라는 말은 이 경우 거짓이다.

### 4.5 정직한 결론 — 실무 JWT는 거의 항상 하이브리드다

취소·세션 목록·탈취 대응을 포기하지 않는 한, **JWT로 인증을 제대로 만들면 결국 어딘가는 stateful이 된다.** 많은 자료가 "JWT는 stateless라 좋다"고 말한 뒤 refresh 토큰을 DB에 저장하는 설계를 제시하면서, 그 순간 stateless가 깨졌다는 사실은 언급하지 않는다.

그러므로 진짜 설계 질문은 "stateless냐 stateful이냐"가 아니라 이것이다:

> **경계선을 어디에 그을 것인가 — 무엇을 stateless로 두고 무엇을 stateful로 둘 것인가?**

§5가 이 질문의 답이다.

---

## 5. Access / Refresh — 경계선 긋기

### 5.1 왜 토큰을 둘로 나누는가

표면적 답: "access 수명을 짧게 해서 탈취 피해를 줄이려고." 맞지만 결과이지 원인이 아니다. §4의 프레임으로 보면:

> **access/refresh 분리는 하나의 인증 시스템 안에 stateless 경로와 stateful 경로를 동시에 두기 위한 장치다.**

이것이 가능한 이유는 **호출 빈도의 압도적 비대칭**이다:

```
                    호출 빈도         저장소 조회 비용      적합한 방식
access 검증    초당 수백 회 ─────────  치명적 ───────────▶  stateless 지향
refresh 검증   15분에 1회 ───────────  무시 가능 ─────────▶  stateful 지향
```

이 비대칭이 공짜 점심을 만든다: **비싼 stateful 검사를 드물게 일어나는 쪽에만 몰아넣으면**, 시스템 전체는 stateful의 통제력을 얻으면서 비용은 거의 내지 않는다.

하나의 토큰으로 합치면 어떻게 되는가 — "자주 노출되면서 오래 사는 토큰"이라는 최악의 조합이 된다. 30일짜리 토큰을 매 요청 네트워크에 흘리는 셈이다.

### 5.2 두 토큰의 정체 — 자격 증명 vs 세션 핸들

그러므로 access와 refresh는 "짧은 것과 긴 것"이 아니라 **범주가 다른 물건**이다:

| | **Access Token** | **Refresh Token** |
|---|---|---|
| 성격 | **자격 증명 (주장)** | **세션 핸들 (참조)** |
| 검증 방식 | 수학 (서명 재계산) | 조회 (저장소 대조) |
| 스펙트럼 위치 (§4.4) | ① 또는 ② | ③ (allowlist) |
| 유효성의 근거 | "서명이 맞고 안 만료됨" | "서버에 이 세션이 존재함" |
| 전송 빈도 | 매 요청 | access 만료 시에만 |
| 노출 표면 | 넓음 (모든 엔드포인트) | 좁음 (refresh 엔드포인트 하나) |
| 수명 (통례) | 5분~1시간 | 수일~수십일 |

refresh는 사실상 **"JWT 옷을 입은 세션 ID"** 다. 이렇게 보면 "왜 refresh를 서버에 저장하나?"라는 질문이 자연스럽게 풀린다 — **원래 세션이니까.**

### 5.3 저장 위치 — XSS와 CSRF의 기하학

토큰을 브라우저 어디에 두느냐가 공격 표면을 결정한다:

| 저장 위치 | XSS | CSRF | 새로고침 유지 | 평가 |
|---|---|---|---|---|
| localStorage | **❌ 완전 노출** | ✓ 안전 | ✓ | access·refresh 모두 부적합 |
| 일반 쿠키 | **❌ 노출** | ❌ 취약 | ✓ | 최악 |
| **httpOnly 쿠키** | ✓ **안전** (JS가 못 읽음) | 대응 필요 (SameSite) | ✓ | **refresh에 최적** |
| **JS 메모리** | 실행 중에만 노출 | ✓ 안전 | ✗ | **access에 최적** |

여기서 표준 조합이 도출된다:

> **access는 `Authorization` 헤더 + 메모리, refresh는 httpOnly 쿠키.**

- access를 쿠키에 안 넣는 이유: 쿠키는 브라우저가 **자동 전송**하므로 CSRF 표면이 된다. `Authorization` 헤더는 자동으로 붙지 않아 **구조적으로 CSRF 면역**이다.
- refresh를 localStorage에 안 넣는 이유: XSS 한 방에 수십 일짜리 재발급권을 통째로 내준다. httpOnly 쿠키는 JS가 읽을 수 없다.

refresh 쿠키의 각 속성이 막는 것:

```
Set-Cookie: refresh=...; HttpOnly; SameSite=Lax; Path=/api/v1/auth; Max-Age=2592000
                         ↑          ↑             ↑
                    XSS로 탈취 불가  CSRF 완화   refresh 엔드포인트에만 전송
                                                (나머지 수백 요청엔 아예 안 실림)
```

access가 메모리 전용이면 새로고침 시 사라진다 — **이것은 버그가 아니라 설계이며**, 복원은 쿠키 속 refresh가 담당한다 (§6 Case 4, silent refresh).

> ⚠️ **프론트엔드 상태 관리 함정 (실전 사례)** — Zustand persist 등에서 "토큰은 저장 안 함"으로 스키마를 좁힐 때, **스토리지 키 버전을 올리지 않으면** 유저 브라우저에 이미 저장된 옛 토큰이 rehydrate로 계속 복원된다. `partialize`는 **쓰기만** 제어한다. 코드상 "저장 안 함"인데 실제로는 남아있는, 리뷰에서 놓치기 쉬운 버그다. (lineup2 M7에서 실제로 겪어 키를 `linenb-auth-v2`로 올렸다.)

### 5.4 Rotation과 재사용 감지 — refresh의 아킬레스건 방어

남은 문제: refresh는 수명이 길어서, **탈취당하면 그 사실을 알 방법이 없다.** 공격자의 갱신 요청은 로그상 정상 갱신과 구분되지 않는다.

**Rotation**(RFC 9700 권고)은 refresh를 **1회용**으로 만들어 이를 탐지 가능하게 바꾼다:

- refresh를 쓸 때마다 새 refresh로 교체된다. 옛것은 그 순간 죽는다.
- 서버(세션)는 "현재 유효한 refresh jti 하나"만 기억한다.
- **이미 소모된 refresh가 다시 제출되면** = 같은 토큰을 가진 자가 둘 이상이라는 뜻 = **탈취 신호.** 세션 family 전체를 폐기한다.

정상 유저와 공격자가 같은 토큰을 갖게 되므로, **둘 중 누가 먼저 쓰든 두 번째 시도가 반드시 걸린다** (§6 Case 5의 다이어그램이 이를 시각화한다). rotation은 탈취를 막지는 못하지만 **탐지하고 피해 창을 "refresh 수명"에서 "access 수명"으로 줄인다.**

**원자성 요구** — 검증과 교체는 반드시 원자적이어야 한다. "읽고 → 비교하고 → 쓰는" 코드를 클라이언트 측(애플리케이션 코드)에서 짜면, 동시 refresh 두 개가 둘 다 옛 jti를 읽고 둘 다 통과한다(TOCTOU race). Redis라면 Lua 스크립트(단일 스레드 원자 실행), RDB라면 조건부 UPDATE + 행 잠금으로 CAS(compare-and-swap)를 저장소 안에서 수행해야 한다.

### 5.5 Fail-open vs Fail-closed — stateful이 강요하는 마지막 결정

stateful 요소를 넣는 순간, 순수 stateless에는 없던 질문이 생긴다: **저장소가 죽으면 어떻게 할 것인가?**

```rust
// ✓ Fail-closed — 저장소 오류를 503으로 전파 (lineup2 extractor.rs)
if state.sessions().is_access_denied(&user.jti, user.user_id, user.iat).await? { ... }

// ✗ Fail-open — 절대 금지
let denied = store.is_access_denied(...).await.unwrap_or(false);
```

fail-open을 택하면 **"저장소를 다운시키는 것"이 곧 "모든 무효화를 우회하는 공격"이 된다.** 폐기된 토큰, 로그아웃된 세션, 정지된 계정이 전부 부활한다. 가용성의 유혹이 크지만, 인증에서는 열려서 실패하느니 닫혀서 실패하는 것이 맞다. 헬스체크(`/readyz`)에 저장소를 포함시켜, 인증할 수 없는 인스턴스는 LB에서 빠지게 하는 것까지가 세트다.

---

## 6. 수명주기 — 시퀀스 다이어그램 7 케이스

이 장은 §4~§5의 원리가 실제 요청 흐름에서 어떻게 작동하는지를 lineup2(M7) 구현 기준으로 그린다. 참여자는 실제 코드 모듈에 대응한다:

| 참여자 | 실제 코드 |
|---|---|
| **Browser** | `frontend/src/lib/api.ts` (apiFetch) · `lib/auth.ts` (메모리 store) · `RequireAuth.tsx` |
| **axum** | `routes/auth.rs` (핸들러) · `auth/extractor.rs` (AuthUser) · `auth/cookie.rs` |
| **Redis** | `auth/session.rs` (SessionStore — Redis 명령의 유일한 접근 지점) |
| **MySQL** | users / requests / offers (세션은 DB에 없음) |

표기 약속: `AT` = access token(15분, HS256, 메모리 전용), `RT` = refresh token(30일, httpOnly 쿠키 `Path=/api/v1/auth`). `jti` = 토큰 개별 ID, `sid` = rotation을 관통하는 세션 family ID (둘 다 UUIDv7).

### Case 1 · 로그인 — 최초 발급

두 토큰이 **서로 다른 채널**로 내려가는 것이 핵심이다. AT는 응답 body(→ JS 메모리), RT는 `Set-Cookie`(→ JS가 접근 불가).

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant A as axum<br/>(routes/auth.rs)
    participant M as MySQL
    participant R as Redis<br/>(SessionStore)

    B->>A: POST /api/v1/auth/login<br/>{ username, password }
    A->>M: SELECT user WHERE username = ?
    M-->>A: user row (argon2 hash 포함)
    A->>A: argon2 verify(password, hash)
    Note over A: sid, refresh_jti, access_jti = UUIDv7 생성<br/>iat/exp는 같은 now에서 계산
    A->>R: create(sid, user_id, refresh_jti, access_jti, device, TTL=30d)
    Note over R: sess:{sid} HASH 생성 (allowlist)<br/>user_sess:{uid} SET에 sid 추가<br/>EXPIRE 30일 — TTL 자멸
    R-->>A: OK
    A-->>B: 200 { access_token, user }<br/>Set-Cookie: refresh=RT₁<br/>HttpOnly · SameSite=Lax<br/>Path=/api/v1/auth · Max-Age=30d
    Note over B: AT → Zustand 메모리에만<br/>(persist에는 user만 — linenb-auth-v2)<br/>RT → 브라우저 쿠키 저장소 (JS 접근 불가)
```

> **왜 채널을 나누나** — AT는 매 요청 노출되므로 짧게 살고, XSS로 훔쳐도 15분짜리다.
> RT는 httpOnly라 XSS로 못 읽고, `Path` 한정이라 refresh 엔드포인트 외에는 아예 전송되지 않는다.

### Case 2 · 일반 API 요청 — stateless 경로 (+ denylist 1왕복)

매 요청마다 도는 **가장 뜨거운 경로**. ①은 I/O가 전혀 없고, ②의 Redis 1왕복이 "즉시 무효화"를 사기 위해 지불하는 유일한 비용이다.

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant E as axum<br/>(extractor.rs)
    participant R as Redis<br/>(SessionStore)
    participant H as axum<br/>(routes/requests.rs)
    participant M as MySQL

    B->>E: GET /api/v1/requests<br/>Authorization: Bearer AT
    rect rgba(120,120,120,0.12)
        Note over E: ① STATELESS — extract(headers, secret)<br/>I/O 없음, CPU 연산만
        E->>E: 서명 검증 (HMAC-SHA256 재계산·비교)
        E->>E: exp 검사 (만료?)
        E->>E: kind == Access 검사 (RT 오용 차단)
    end
    rect rgba(120,120,120,0.12)
        Note over E,R: ② STATEFUL — is_access_denied(jti, uid, iat)<br/>파이프라인 1왕복
        E->>R: EXISTS deny:jti:{jti}<br/>GET deny:user:{uid}
        R-->>E: (false, watermark 없음)
    end
    E->>H: AuthUser { user_id, dong, line_no, ... }
    H->>M: SELECT ... JOIN users u<br/>WHERE u.dong = ? AND u.line_no = ?
    M-->>H: rows (이웃 격리 강제)
    H-->>B: 200 [ ... ]
```

> **순서가 설계다** — stateless 검사가 먼저라서 위조·만료 토큰은 Redis에 닿기 전에 걸러진다.
> 무효 토큰 폭주가 Redis 부하로 번지지 않는다.

### Case 3 · Access 만료 → Silent Refresh (rotation) → 재시도

15분마다 자연스럽게 일어나는 흐름. 유저는 아무것도 느끼지 못한다. rotation의 핵심은 **Lua CAS 안에서 검증과 교체가 원자적**이라는 것.

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser<br/>(apiFetch)
    participant E as axum<br/>(extractor.rs)
    participant A as axum<br/>(auth.rs refresh)
    participant R as Redis<br/>(SessionStore)

    B->>E: GET /api/v1/requests<br/>Bearer AT (만료됨)
    E->>E: exp 검사 실패 (stateless — Redis 안 감)
    E-->>B: 401 Unauthorized

    Note over B: apiFetch가 401 감지<br/>동시 요청 여럿이어도 refresh는<br/>in-flight Promise 공유 — 1회만

    B->>A: POST /api/v1/auth/refresh<br/>Cookie: refresh=RT₁ (브라우저 자동 첨부)
    A->>A: RT₁ 서명·exp·kind==Refresh 검증
    rect rgba(120,120,120,0.12)
        Note over A,R: rotate() — Lua CAS 원자 실행
        A->>R: EVAL: sess:{sid} 존재? &&<br/>cur_refresh_jti == RT₁.jti ?
        Note over R: 일치 → cur_refresh_jti := RT₂.jti<br/>cur_access_jti := AT₂.jti<br/>rotations += 1, EXPIRE 30d 갱신 (rolling)
        R-->>A: "ok"
    end
    A-->>B: 200 { access_token: AT₂ }<br/>Set-Cookie: refresh=RT₂ (교체)
    Note over B: RT₁은 이 순간 죽었다 (1회용)

    B->>E: GET /api/v1/requests<br/>Bearer AT₂ (자동 재시도 1회)
    E-->>B: 200 [ ... ]
```

> **read-then-write로 짜면 안 되는 이유** — HGET으로 읽고 애플리케이션에서 비교 후 HSET하면,
> 동시 refresh 두 개가 둘 다 옛 jti를 읽고 둘 다 통과한다(TOCTOU). Lua는 Redis 단일 스레드에서
> 원자 실행되므로 반드시 한쪽만 이긴다.

### Case 4 · 새로고침 — RequireAuth 부트스트랩

AT는 메모리 전용이므로 새로고침하면 사라진다. **이건 버그가 아니라 설계**다 — 복원은 쿠키 속 RT가 담당한다.

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser<br/>(RequireAuth)
    participant A as axum<br/>(auth.rs refresh)
    participant R as Redis<br/>(SessionStore)

    Note over B: 새로고침 — JS 메모리 초기화<br/>AT 소실, user만 persist에서 복원<br/>RT는 쿠키에 살아있음

    B->>B: RequireAuth 마운트<br/>→ 복원 중 스피너 표시
    B->>A: POST /api/v1/auth/refresh<br/>Cookie: refresh=RT (자동 첨부)

    alt 세션 살아있음
        A->>R: rotate(sid, RT.jti → RT′, AT′)
        R-->>A: "ok"
        A-->>B: 200 { access_token: AT′ } + Set-Cookie: RT′
        B->>B: AT′ 메모리 적재 → 자식 라우트 렌더
    else 세션 없음/만료 ("gone")
        A->>R: rotate(...)
        R-->>A: "gone"
        A-->>B: 401 + refresh 쿠키 제거 (Max-Age=0)
        B->>B: 로그인 페이지로 리다이렉트
    end
```

> **persist 함정 (M7 실전 Critical)** — persist 스키마에서 토큰을 빼도, 키 버전을 안 올리면
> 유저 브라우저에 **이미 저장된 옛 토큰이 rehydrate로 되살아난다.** `partialize`는 쓰기만 제어한다.
> 그래서 키가 `linenb-auth-v2`다.

### Case 5 · 탈취 시나리오 — 재사용 감지 → family 폐기 🚨

rotation이 존재하는 진짜 이유. 공격자가 RT₁을 복사해가면 **정상 유저와 공격자가 같은 토큰을 갖게 되고**, 둘 중 누가 먼저 쓰든 **두 번째 시도가 반드시 걸린다** (RFC 9700).

```mermaid
sequenceDiagram
    autonumber
    participant U as 정상 유저
    participant X as 공격자<br/>(RT₁ 복사함)
    participant A as axum<br/>(auth.rs refresh)
    participant R as Redis<br/>(SessionStore)

    Note over U,X: 둘 다 RT₁ 보유 — 서버는 아직 모른다

    U->>A: POST /auth/refresh (RT₁)
    A->>R: rotate: cur == RT₁.jti ?
    Note over R: 일치 → cur := RT₂.jti
    R-->>A: "ok"
    A-->>U: 200 AT₂ + Set-Cookie: RT₂
    Note over U: 정상 유저는 RT₂로 갈아탐

    X->>A: POST /auth/refresh (RT₁ ← 이미 소모된 토큰)
    A->>R: rotate: cur(RT₂.jti) == RT₁.jti ?
    R-->>A: "reused" 🚨 탈취 신호
    rect rgba(200,60,60,0.15)
        Note over A,R: family 전체 폐기
        A->>R: revoke(sid)<br/>→ sess:{sid} DEL, user_sess에서 SREM<br/>→ cur_access_jti 반환
        A->>R: deny_access(cur_access_jti, 잔여 TTL)
        Note over R: 살아있던 AT₂도 즉시 차단
    end
    A-->>X: 401 { error: "token_reuse_detected" }<br/>refresh 쿠키 제거 (Max-Age=0)

    Note over U: 다음 refresh 시 "gone" → 재로그인<br/>불편하지만 계정은 지켜졌다
```

> 순서가 반대여도 결과는 같다 — 공격자가 먼저 쓰면 정상 유저의 다음 refresh가 "reused"로 걸린다.
> rotation은 탈취를 **막지** 못하지만 **탐지하고 피해 창을 30일 → 최대 15분으로 줄인다.**

### Case 6 · 로그아웃 — 2계층 정리

"저장소에서 RT만 지우면 로그아웃"은 절반이다. **이미 발급된 AT가 15분 더 살아있기 때문**에, stateful 정리(세션 삭제)와 stateless 보정(denylist)이 세트다.

**6-a. 개별 로그아웃 — `deny:jti`**

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant A as axum<br/>(auth.rs logout)
    participant R as Redis<br/>(SessionStore)

    B->>A: POST /api/v1/auth/logout<br/>Cookie: refresh=RT
    A->>A: RT 검증 → sid 획득
    A->>R: revoke(sid)
    Note over R: sess:{sid} DEL (→ RT 재사용 원천 불가)<br/>user_sess:{uid}에서 SREM
    R-->>A: RevokedSession { cur_access_jti }
    A->>R: deny_access(cur_access_jti, 잔여수명)
    Note over R: deny:jti:{jti} = 1, TTL ≤ 15분<br/>AT가 어차피 죽을 시각 이후엔 자멸
    A-->>B: 204 + refresh 쿠키 제거 (Max-Age=0)
    Note over B: 메모리 AT 폐기, user store 초기화

    B--)A: (탈취자가 옛 AT로 요청해도)
    A--)R: is_access_denied → deny:jti HIT
    A--)B: 401 — 즉시 무효화 성립
```

**6-b. 전체 로그아웃 — watermark로 O(1) 압축**

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant A as axum<br/>(auth.rs logout-all)
    participant R as Redis<br/>(SessionStore)

    B->>A: POST /api/v1/auth/logout-all<br/>Bearer AT
    A->>R: revoke_all(user_id)
    Note over R: SMEMBERS user_sess:{uid} → sid 목록<br/>모든 sess:{sid} DEL + user_sess DEL
    Note over R: deny:user:{uid} = now + 1 (TTL ≤ 15분)<br/>jti N개 대신 타임스탬프 하나 — O(N) → O(1)
    R-->>A: OK
    A-->>B: 204

    Note over A: 이후 모든 요청의 extractor 검사:<br/>iat < watermark → 401<br/>+1인 이유: iat가 초 단위라 같은 초<br/>발급분(iat == now)까지 확실히 덮는다
```

> denylist의 저장량이 문제되지 않는 이유 — **AT가 어차피 죽는 시각 이후에는 denylist에 남길 이유가 없다**
> (만료 토큰은 stateless 검사에서 걸린다). 그래서 denylist 크기는 "최근 access TTL 내 로그아웃 수"로
> 상한이 잡히고, TTL 자멸이라 청소 배치도 필요 없다.

### Case 7 · Redis 장애 — Fail-closed

stateful을 도입한 순간 생기는 새 질문: "저장소가 죽으면?" 답은 **닫혀서 실패**다. `From⟨RedisError⟩ → ServiceUnavailable`이라 `?` 한 글자로 전파된다.

```mermaid
sequenceDiagram
    autonumber
    participant B as Browser
    participant E as axum<br/>(extractor.rs)
    participant R as Redis 💀
    participant LB as LB / readyz

    B->>E: GET /api/v1/requests<br/>Bearer AT (유효한 토큰)
    E->>E: ① stateless 검증 통과
    E->>R: ② is_access_denied(...)
    R--xE: 연결 실패 (RedisError)
    Note over E: ? 연산자 → From⟨RedisError⟩<br/>→ AppError::ServiceUnavailable
    E-->>B: 503 Service Unavailable
    Note over B,E: 유효한 토큰인데도 거부 — 의도된 것.<br/>fail-open이면 "Redis 다운 = 모든 폐기 우회"가 되어<br/>Redis 공격이 곧 권한 상승 수단이 된다

    LB->>E: GET /readyz
    E->>R: PING
    R--xE: 실패
    E-->>LB: 503 → LB가 인스턴스 제외
    Note over LB: 인증 못 하는 인스턴스는<br/>트래픽을 받으면 안 된다
```

### 케이스별 경로 요약

| Case | 트리거 | 경로 | 저장소 연산 | 결과 |
|---|---|---|---|---|
| 1 로그인 | 사용자 | stateful | `create` (HSET+SADD) | AT(body) + RT(쿠키) |
| 2 일반 API | 매 요청 | stateless + 1왕복 | `EXISTS`+`GET` (pipeline) | 200 |
| 3 갱신 | AT 만료(15분) | stateful | `rotate` (Lua CAS) → "ok" | AT′+RT′, RT 1회용 소모 |
| 4 새로고침 | F5 | stateful | `rotate` → "ok"/"gone" | 복원 또는 재로그인 |
| 5 재사용 | 탈취된 RT | stateful | `rotate` → **"reused"** | family 폐기 + 401 🚨 |
| 6 로그아웃 | 사용자 | stateful + stateless 보정 | `revoke`+`deny_access` / `revoke_all`+watermark | 즉시 무효화 |
| 7 장애 | Redis 다운 | — | 에러 전파 | **503 fail-closed** |

---

## 7. 흔한 오해와 안티패턴

인터넷 자료(블로그·튜토리얼)에서 반복적으로 발견되는 부정확한 서술들이다. 앞 3개는 개념 오류, 뒤 4개는 **그대로 따라 하면 실제로 취약해지는** 설계다.

### 오해 ① "서명 = 암호화"

서명은 비가역 MAC이고 페이로드는 전혀 숨겨지지 않는다 (§3.1). 이 오해가 "페이로드에 민감정보 저장" 사고로 이어진다.

### 오해 ② "키와 메시지를 합쳐서 해시하면 서명"

`SHA256(key ‖ msg)` 직접 구현은 길이 확장 공격에 뚫린다 (§3.3). HMAC의 이중 중첩이 바로 그 방어다.

### 오해 ③ "JWT는 stateless라서 확장성 문제가 없다" (…라고 말한 뒤 refresh를 DB에 저장)

refresh를 서버에 저장하는 순간 그 시스템은 stateful이다 (§4.5). stateless를 장점으로 내세우면서 동시에 포기하는 자기모순이 흔하며, 포기 자체가 나쁜 게 아니라 **포기했다는 사실을 인식하지 못하는 것**이 문제다 — 인식하지 못하면 fail-closed(§5.5) 같은 후속 결정도 놓친다.

### 안티패턴 ④ "Refresh가 만료됐으면 Access로 Refresh를 재발급" ⚠️

**신뢰 방향의 역전.** access는 "노출이 잦은 대신 수명이 짧다"는 전제 위의 저신뢰 토큰이다. 그것으로 장수명 재발급권을 발급하면 **access 한 번 탈취 = 영구 장악**이 되어 분리의 의미가 전부 소멸한다.

> **올바른 규칙: refresh는 오직 refresh로부터만 나온다. access는 어떤 경우에도 refresh를 발급시키지 못한다.**

애초에 refresh(30일)가 access(15분)보다 먼저 만료되는 상황 자체가 수명 설정이 뒤집혔다는 신호다.

### 안티패턴 ⑤ "매 요청에 access와 refresh를 둘 다 헤더에 담아 전송" ⚠️

refresh를 매 요청 네트워크에 흘리는 것 — "노출 빈도를 낮춰 안전성을 확보한다"는 refresh의 설계 전제를 정면으로 무너뜨린다. 올바른 배치는 §5.3: access는 헤더로 모든 API에, refresh는 `Path` 한정 httpOnly 쿠키로 refresh 엔드포인트에만.

### 안티패턴 ⑥ "토큰은 쿠키든 localStorage든 편한 곳에 저장" ⚠️

저장 위치별 위험이 전혀 다르다 (§5.3의 XSS/CSRF 매트릭스). localStorage의 토큰은 XSS 한 방에 전부 유출된다. access = 메모리, refresh = httpOnly 쿠키가 답이다.

### 안티패턴 ⑦ "로그아웃 = 저장소에서 refresh 삭제" ⚠️

절반만 맞다. refresh 삭제로 재발급은 막히지만 **이미 발급된 access는 만료까지 살아있다.** 즉시 무효화가 요구사항이라면 stateless 쪽 보정(denylist 등록)까지가 세트다 (§6 Case 6).

---

## 8. 실전 매핑 — lineup2 (M7) 구현

일반 원리가 실제 코드 어디에 어떻게 구현되어 있는지의 지도. (설계 근거 문서는 `PLAN2.md`, 태스크별 기록은 `dev-m7-log.md`, 상세 위치 참조는 `access-refresh-token2.md`.)

### 8.1 아키텍처 결정 (PLAN2 ADR 요약)

| ADR | 결정 | 이 문서의 근거 절 |
|---|---|---|
| ADR-2 | refresh는 httpOnly 쿠키로만 이동, body/localStorage 노출 금지 | §5.3 |
| ADR-4 | **하이브리드**: 세션 allowlist(refresh) + access denylist | §4.4, §5.1 |
| — | rotation 1회용 + 재사용 감지 시 family 폐기 | §5.4 |
| — | fail-closed: Redis 오류 → 503 | §5.5 |

### 8.2 코드 지도

| 모듈 | 역할 | 원리 대응 |
|---|---|---|
| `auth/jwt.rs` | Claims 정의, HS256 encode/decode | §2.2, §3.5 |
| `auth/extractor.rs` | `extract()` 순수 함수(stateless) + `from_request_parts`(stateful 검사) | §4, §6 Case 2 |
| `auth/session.rs` | SessionStore — **Redis 명령의 유일한 접근 지점**, rotation Lua CAS | §5.4, §6 |
| `auth/cookie.rs` | refresh 쿠키 빌더 (HttpOnly/SameSite=Lax/Path 한정) | §5.3 |
| `auth/password.rs` | argon2 hash/verify | §1.1 |
| `routes/auth.rs` | signup/login/refresh/logout/logout-all/sessions/me | §6 전체 |
| `frontend/lib/api.ts` | apiFetch: 401 → 쿠키 refresh(in-flight 공유) → 1회 재시도 | §6 Case 3 |
| `frontend/lib/auth.ts` | access 메모리 전용, persist는 user만 (`linenb-auth-v2`) | §5.3 |
| `RequireAuth.tsx` | silent refresh 부트스트랩 | §6 Case 4 |

**경계선이 타입에 새겨져 있다** — `extract()`의 시그니처는 `(headers, secret)`만 받는다. Redis 커넥션이 인자에 없으므로, stateless 경로에 상태 검사를 밀어넣으려면 시그니처를 고쳐야 하고 리뷰에서 반드시 드러난다. 덕분에 단위 테스트 7개가 DB/Redis 없이 돈다.

### 8.3 Redis 키 4종

```
sess:{sid}          HASH  세션 실체 (allowlist)   — 있어야 refresh 유효, TTL=30d
user_sess:{uid}     SET   유저의 sid 목록          — 세션 목록/전체 로그아웃용
deny:jti:{jti}      1     개별 access 차단         — TTL ≤ access 잔여 수명
deny:user:{uid}     ts    유저 전체 watermark      — TTL ≤ access TTL
```

전부 **TTL 자멸**이라 청소 배치가 없다. Redis가 유실돼도 "전원 재로그인"일 뿐 데이터 손실이 아니므로 AOF 없이 운용한다 (소멸 허용).

### 8.4 위험 대응표

| 위험 | 대응 | 근거 절 |
|---|---|---|
| 동시 refresh race | rotation Lua CAS — 검증·교체 원자화 | §5.4 |
| refresh 탈취 | 1회용 + 재사용 감지 시 family 폐기 | §5.4, Case 5 |
| 폐기된 access 잔존 | `deny:jti` + `deny:user` watermark (≤15분 창 차단) | Case 6 |
| Redis 다운 | fail-closed 503, `/readyz` 포함 | §5.5, Case 7 |
| FE 토큰 잔존 | localStorage 금지 — 메모리 + httpOnly 쿠키만, persist 키 버전 관리 | §5.3 |
| 로그로 토큰 유출 | 토큰 값/jti를 로그에 남기지 않음 — user_id/sid까지만 | — |

### 8.5 남은 항목 (PLAN2 §7)

| 항목 | 사는 것 |
|---|---|
| refresh absolute cap | rolling 30일의 절대 상한 ("최초 로그인 후 90일이면 무조건 재로그인") — 현재는 계속 쓰면 무한 갱신 |
| 유저당 세션 수 상한 | allowlist(`user_sess:{uid}`) 무한 증가 방지 |
| 비밀번호 변경 시 전체 무효화 | 계정 탈취 대응 기본기 — `revoke_all` 호출만 남음 (배관은 있음) |
| `COOKIE_SECURE=true` | HTTPS 배포 시 필수 — 없으면 httpOnly 쿠키가 평문으로 전송돼 §5.3 방어가 무력화 |

---

## 9. 체크리스트 · 용어집 · 참고 자료

### 9.1 설계·리뷰 체크리스트

**서명 (축 A)**

- [ ] 검증 알고리즘을 서버가 고정하는가 (`alg` 헤더를 믿지 않는가)? `none` 거부?
- [ ] HS256 시크릿이 32바이트 이상의 랜덤 값인가?
- [ ] 서명 비교가 상수 시간인가? (라이브러리 사용 시 대개 해결)
- [ ] 발급자≠검증자 구조라면 비대칭키(RS256/ES256)인가?

**클레임**

- [ ] 페이로드에 비밀(연락처·식별번호·내부 플래그)이 없는가?
- [ ] 모든 토큰에 `exp`가 있는가? access에 `jti`가 있는가?
- [ ] 각 커스텀 클레임이 "access TTL만큼 낡아도 되는 값"인가?
- [ ] access/refresh를 구분하는 클레임(`kind` 등)이 있고 검증하는가?

**상태 (축 B)**

- [ ] 즉시 무효화 요구사항을 명시했는가? (로그아웃/정지/비번 변경/기기 분실)
- [ ] denylist/allowlist 중 무엇을 어느 토큰에 쓰는지 결정했는가?
- [ ] rotation이 저장소 안에서 원자적(CAS)인가? 재사용 감지 시 family 폐기하는가?
- [ ] 저장소 장애 시 fail-closed인가? 헬스체크에 저장소가 포함되는가?
- [ ] 로그아웃이 2계층(세션 삭제 + access denylist)인가?

**브라우저**

- [ ] refresh가 httpOnly + SameSite + Path 한정 쿠키인가? (프로덕션은 + Secure)
- [ ] access가 메모리 전용인가? persist 스키마 변경 시 키 버전을 올렸는가?
- [ ] 401 → refresh → 재시도가 1회 한정이고 in-flight 공유가 되는가?

### 9.2 용어집

| 용어 | 정의 |
|---|---|
| JWT / JWS / JWE | 토큰 표준(RFC 7519) / 서명형 — 통상 "JWT" (7515) / 암호화형 (7516) |
| 클레임 (claim) | 페이로드 안의 key-value 정보 조각. 등록 클레임(iss/sub/aud/exp/nbf/iat/jti) + 커스텀 |
| MAC / HMAC | 키 있는 무결성 태그 / 해시 기반 MAC 구성법 (RFC 2104, 이중 중첩) |
| Secret key | **대칭** 공유 비밀키 — HS256. 검증자 = 잠재적 발급자 |
| Private / Public key | **비대칭** 서명 전용(비공개) / 검증 전용(공개) — RS256, ES256 |
| Stateless / Stateful | 서버가 클라이언트 상태를 기억하지 않음 / 기억함 (§4) |
| Denylist / Allowlist | 예외만 저장(기본 유효) / 전부 저장(기본 무효) (§4.4) |
| Rotation | refresh 1회용화 — 사용 즉시 새것으로 교체 (§5.4) |
| Family (세션 family) | 한 로그인에서 rotation으로 이어지는 토큰 계보. `sid`로 식별 |
| 재사용 감지 | 소모된 refresh의 재제출 = 탈취 신호 → family 폐기 (RFC 9700) |
| Watermark | "이 시각 이전 발급분 전부 무효" 타임스탬프 — O(1) 전체 무효화 |
| TOCTOU | time-of-check to time-of-use race — 검증과 사용 사이의 틈 |
| CAS | compare-and-swap — 비교와 교체를 원자적으로 |
| Fail-closed / Fail-open | 의존성 장애 시 거부 / 통과. 인증은 fail-closed (§5.5) |
| Silent refresh | 새로고침·만료 시 쿠키 refresh로 사용자 모르게 세션 복원 |
| XSS / CSRF | 스크립트 주입 (httpOnly로 방어) / 위조 요청 (SameSite·헤더 방식으로 방어) |

### 9.3 참고 표준

| 문서 | 내용 |
|---|---|
| RFC 7519 | JSON Web Token (JWT) — 클레임 정의 |
| RFC 7515 / 7516 / 7518 / 7517 | JWS(서명) / JWE(암호화) / JWA(알고리즘) / JWK(키 표현) |
| RFC 2104 | HMAC 구성법 |
| RFC 8725 | JWT Best Current Practices — alg:none·혼동 공격 등 |
| RFC 9700 | OAuth 2.0 Security BCP — refresh rotation·재사용 감지 권고 |
| RFC 6749 / 6750 | OAuth 2.0 프레임워크 / Bearer 토큰 사용법 |

---

## 맺음 — 한 문장씩

1. **JWT는 암호화가 아니라 서명이다.** 페이로드는 평문이고, 보장은 "못 바꾼다"이지 "못 본다"가 아니다.
2. **HMAC은 이중 중첩 해시다.** 단순 이어붙이기는 길이 확장 공격에 뚫린다.
3. **Secret key(공유)와 private key(비공유)는 정반대 개념이다.** 발급자=검증자면 HS256, 아니면 RS256/ES256.
4. **`alg`는 공격자 입력이다.** 검증 알고리즘은 서버가 고정한다.
5. **Stateless의 본질은 저장 책임의 이관이다.** 상태는 사라진 게 아니라 네트워크 위로 옮겨갔다.
6. **취소 가능성과 무상태성은 동시에 가질 수 없다.** 즉시 취소를 원하면 서버는 반드시 뭔가 기억해야 한다.
7. **실무 JWT는 거의 항상 하이브리드다.** 질문은 "stateless냐"가 아니라 "경계선을 어디에 긋느냐"다.
8. **access/refresh 분리가 그 경계선이다.** 호출 빈도의 비대칭이 이 분리를 공짜에 가깝게 만든다.
9. **refresh는 JWT 옷을 입은 세션이다.** 그래서 저장하고(allowlist), 회전시키고(1회용), 재사용을 감지한다.
10. **stateful을 도입한 순간 장애 정책이 새 질문이 된다.** 인증에서는 fail-closed가 답이다.
