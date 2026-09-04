# HTTP 쿠키(Cookie) 완전 정리

> 브라우저·UI 코드·서버가 각각 무엇을 하는지, 그리고 실무에서 실제로 어떻게 쓰이는지까지.
> JWT 기술 보고서(`jwt-token-technical-report.docx`) 7.3절의 보충 자료.

---

## 1. 쿠키란 무엇인가

### 1.1 정의

쿠키는 **서버가 브라우저에게 보관을 지시한 작은 키=값 데이터**이며, 브라우저는 이를 저장했다가 조건이 맞는 요청에 자동으로 다시 실어 보낸다. HTTP 표준 RFC 6265가 규정한다.

### 1.2 왜 필요한가 — HTTP의 무상태성

HTTP는 본래 **무상태(stateless)** 프로토콜이다. 요청 하나하나가 독립적이며, 서버는 "방금 로그인한 그 사람"과 "지금 상품을 조회하는 사람"이 같은 사람인지 알 방법이 없다.

```
[상태가 없다면]
  요청 1: POST /login  (성공)
  요청 2: GET /orders  → 서버: "당신이 누구인지 모릅니다"
```

쿠키는 이 문제에 대한 해법으로, **요청과 요청 사이를 잇는 식별자를 브라우저에 남기는 방식**이다. 인증, 장바구니, 언어 설정, 광고 추적은 모두 이 하나의 메커니즘 위에 올라간 응용이다.

### 1.3 핵심 계약 — 세 주체의 역할

| 주체 | 할 수 있는 일 | 할 수 없는 일 |
|---|---|---|
| **서버** | `Set-Cookie` 응답 헤더로 저장·교체·삭제를 **지시**<br>요청의 `Cookie` 헤더를 **읽기** | 브라우저의 쿠키 저장소를 직접 조회·탐색 |
| **브라우저 / WebView** | 사이트별 격리 저장, 매칭 규칙 검사, 자동 첨부, 만료 관리, 보안 속성 집행 | — (실질적 주체) |
| **UI 코드(JS)** | non-HttpOnly 쿠키를 `document.cookie`로 읽기·쓰기<br>교차 출처 요청에 `credentials` 지정 | **HttpOnly 쿠키 접근 (원천 차단)** |

> **가장 반직관적인 사실**: 정상적인 인증 쿠키 처리에서 UI 코드가 할 일은 **없다**. 저장과 전송은 전적으로 브라우저의 몫이다.

---

## 2. 쿠키의 구성 요소

### 2.1 Set-Cookie 헤더의 해부

```
Set-Cookie: refresh_token=Xk3f...q9w; HttpOnly; Secure; SameSite=Lax;
            Path=/api/auth; Max-Age=1209600; Domain=example.com
            └──── 이름=값 ────┘ └──────────── 속성(attributes) ────────────┘
```

### 2.2 속성별 상세

| 속성 | 역할 | 지정하지 않으면 | 실무 권장 |
|---|---|---|---|
| **이름=값** | 실제 데이터. 쿠키 1개 약 **4KB** 제한 | — | 값은 짧게. 큰 데이터는 서버에 두고 식별자만 |
| **Domain** | 쿠키를 전송할 도메인 범위 | **host-only** — 설정한 호스트에만 전송 | 미지정(host-only)이 안전. 서브도메인 공유가 꼭 필요할 때만 지정 |
| **Path** | 쿠키를 첨부할 경로 접두사 | `/` (전 경로) | 인증 쿠키는 `/api/auth` 등으로 **최소화** |
| **Expires / Max-Age** | 수명. Max-Age는 초 단위(우선순위 높음) | **세션 쿠키** — 브라우저 종료 시 소멸 | 로그인 유지 필요 시 Max-Age 지정 |
| **Secure** | HTTPS 연결에서만 전송 | 평문 HTTP로도 전송(도청 위험) | 운영은 **항상 지정**. 로컬 개발 시에만 해제 |
| **HttpOnly** | JS(`document.cookie`) 접근 차단 | JS가 읽고 쓸 수 있음 | 인증 쿠키는 **필수** |
| **SameSite** | 교차 사이트 요청에 첨부할지 제어 | Chrome 등은 **Lax**로 취급 | `Lax`(기본) / 엄격히는 `Strict` / 서드파티는 `None`(+Secure 필수) |
| **Partitioned** (CHIPS) | 삽입된 최상위 사이트별로 쿠키를 격리 | 기존 방식 | 서드파티 쿠키 폐지 대응. 필요 시 |

### 2.3 SameSite 값의 정확한 의미

| 값 | 교차 사이트 GET 네비게이션<br>(외부 링크 클릭) | 교차 사이트 POST<br>(폼·fetch) | 서브리소스<br>(img, iframe) |
|---|---|---|---|
| `Strict` | ❌ 미첨부 | ❌ 미첨부 | ❌ 미첨부 |
| `Lax` | ✅ 첨부 | ❌ **미첨부** | ❌ 미첨부 |
| `None` | ✅ 첨부 | ✅ 첨부 | ✅ 첨부 (Secure 필수) |

> **핵심**: `Lax`도 **교차 사이트 POST를 차단**하므로, 인증 엔드포인트를 POST 전용으로 두면 CSRF 방어가 성립한다. 외부 링크 진입 시 로그인이 풀리는 `Strict`의 UX 마찰이 없어 실무에서 널리 쓰인다.

---

## 3. 동작 원리 — 4단계

### 3.1 전체 흐름

```
① 최초 요청       GET /                    → (Cookie 헤더 없음)
② 서버의 지시     ← 200 OK
                    Set-Cookie: session=abc; HttpOnly; Max-Age=1209600
③ 브라우저 저장   [쿠키 저장소] (이름, Domain, Path)를 식별자로 기록
④ 자동 재전송     GET /orders
                    Cookie: session=abc      ← 브라우저가 스스로 첨부
⑤ 서버 확인       세션 조회 → 사용자 식별 → 200 OK
```

### 3.2 각 단계에서 브라우저가 하는 일

**저장 (수신 시)**
- `(이름, Domain, Path)` 세 값을 **식별자**로 저장한다.
- 같은 식별자로 새 `Set-Cookie`가 오면 **덮어쓴다** → 값 교체(회전)의 원리.
- `Max-Age`/`Expires` 있음 → **디스크**에 저장(재시작 생존, persistent 쿠키)
- 없음 → **메모리**에만(브라우저 종료 시 소멸, 세션 쿠키)

**자동 첨부 (요청 직전)** — 아래 조건을 **모두** 통과한 쿠키만 첨부
1. **도메인 일치** — host-only는 정확히 일치, Domain 지정 시 서브도메인 포함
2. **경로 일치** — 요청 경로가 `Path`로 시작
3. **Secure** — 쿠키가 Secure면 연결이 HTTPS인가
4. **SameSite** — 요청 출처가 규칙상 허용되는가

통과 시 `Cookie: 이름=값; 이름2=값2` 형태로 **하나의 헤더에 합쳐** 전송한다.

**소멸**
- `Max-Age` 경과 → 브라우저가 자동 삭제
- 서버가 같은 식별자로 `Max-Age=0` 전송 → 즉시 삭제 (**"삭제"의 실체**)
- 사용자 수동 삭제, 시크릿 모드 종료

> **주의**: 서버의 삭제 지시가 유실되면 쿠키는 남는다. 따라서 **진짜 무효화는 항상 서버 측 상태(세션 레코드 삭제)로** 이루어져야 한다.

---

## 4. 쿠키의 종류

### 4.1 수명 기준

| 종류 | 조건 | 저장 위치 | 소멸 시점 |
|---|---|---|---|
| **세션 쿠키** | Max-Age/Expires 없음 | 메모리 | 브라우저 완전 종료 |
| **영속 쿠키(persistent)** | Max-Age/Expires 있음 | 디스크 | 지정 시각 경과 |

### 4.2 출처 기준

| 종류 | 정의 | 예 | 현황 |
|---|---|---|---|
| **1st-party** | 현재 방문 중인 사이트가 설정 | `amazon.com` 방문 중 `.amazon.com` 쿠키 | 정상 사용 |
| **3rd-party** | 페이지에 삽입된 외부 도메인이 설정 | `.amazon-adsystem.com` 광고 쿠키 | 브라우저들이 **단계적 차단** 중 |

### 4.3 용도 기준 (실서비스 관찰)

| 분류 | 예시 이름 | 대표 속성 | 특징 |
|---|---|---|---|
| **인증 토큰** | `at-main`, `session_token`, `refresh_token` | HttpOnly ✓ Secure ✓ | 유출 시 계정 탈취. 최고 등급 보호 |
| **기기 식별** | `ubid-main` | 수명 수 년 | 로그인 전부터 존재. 이상 탐지 기반 |
| **익명 세션** | `session-id` | — | 비로그인 장바구니 등. 로그인 시 승격 |
| **환경 설정** | `theme`, `lc-main`, `i18n-prefs` | HttpOnly ✗ | JS가 읽어 UI에 반영 |
| **분석·측정** | `AMCV_...`, `csm-hit` | HttpOnly ✗ | 분석 스크립트가 직접 조작 |
| **광고·개인화** | `ad-id` | SameSite=None | 별도 도메인의 3rd-party |

> 실서비스의 쿠키가 10개 이상인 이유는 **용도가 다르기 때문**이며, 조직 단위(인증팀·국제화팀·분석팀·광고팀)로 각각 추가된 결과이기도 하다.

---

## 5. 주요 사용 목적

| 목적 | 설명 | 구현 형태 |
|---|---|---|
| **세션 관리** | 로그인 상태 유지, 장바구니, 게임 스코어 | 세션 ID 또는 Refresh Token을 HttpOnly 쿠키로 |
| **개인화** | 언어·통화·테마·다크모드 등 사용자 선호 | non-HttpOnly 쿠키(JS가 읽음) 또는 localStorage |
| **사용자 추적** | 방문 흐름·체류 시간 등 행동 분석 | 분석 스크립트가 생성·조작 |
| **광고 타겟팅** | 관심사 기반 광고 노출 | 3rd-party 쿠키(폐지 흐름 → 대체 기술 이행 중) |

### 5.1 아키텍처 관점의 세 가지 패턴

| 패턴 | 구성 | 적합 |
|---|---|---|
| **순수 세션 쿠키** | 쿠키에 세션 ID만, 상태는 전부 서버 | 전통적 서버 렌더링 웹, 단일 도메인 |
| **순수 토큰(헤더)** | 쿠키 없이 `Authorization` 헤더만 | 모바일 네이티브, 서버 간 API |
| **하이브리드 (권장)** | Refresh Token → HttpOnly 쿠키<br>Access Token → JS 메모리 + 헤더 | **현대 SPA / WebView 앱** |

하이브리드는 각 수단의 장점만 취한다 — 장기 자격증명은 XSS로부터 격리하고(쿠키), 단기 토큰은 CSRF와 무관하게 나른다(헤더).

---

## 6. 쿠키 vs 세션 vs 웹 스토리지

### 6.1 저장 수단 비교

| 항목 | 쿠키 | localStorage | sessionStorage | 서버 세션 |
|---|---|---|---|---|
| 저장 위치 | 브라우저(+서버 전송) | 브라우저 | 브라우저(탭 단위) | **서버** |
| 용량 | ~4KB | ~5–10MB | ~5–10MB | 사실상 무제한 |
| **서버 자동 전송** | **✅ 있음** | ❌ 없음 | ❌ 없음 | (쿠키가 매개) |
| JS 접근 | HttpOnly면 불가 | 가능 | 가능 | 불가 |
| 수명 | 속성으로 지정 | 영구(수동 삭제까지) | 탭 종료 시 | 서버 정책 |
| 탭 간 공유 | ✅ | ✅ | ❌ | ✅ |
| XSS 취약 | HttpOnly면 안전 | **취약** | **취약** | 안전 |
| CSRF 취약 | **대책 필요** | 무관 | 무관 | 대책 필요 |

### 6.2 선택 기준

```
서버가 매 요청마다 알아야 하는가?
├─ 예 → 쿠키 (자동 전송이 필요한 유일한 경우)
│        └─ 민감한가? → HttpOnly + Secure + SameSite
└─ 아니오 → 웹 스토리지
         ├─ 탭을 닫으면 사라져야 하나? → sessionStorage
         └─ 유지되어야 하나? → localStorage (단, 토큰 저장은 금지)
```

> **"쿠키 vs 세션"은 대립 개념이 아니다.** 세션은 서버 측 저장 방식이고, 쿠키는 그 세션 ID를 나르는 전송 수단이다. 통상 함께 쓰인다.

---

## 7. 보안 주의사항

### 7.1 주요 위협과 대응

| 위협 | 내용 | 대응 |
|---|---|---|
| **XSS** | 주입된 스크립트가 쿠키·스토리지를 탈취 | `HttpOnly` + CSP + 입력 검증 |
| **CSRF** | 쿠키 자동 전송을 악용한 위조 요청 | `SameSite=Lax/Strict` + CSRF 토큰 + POST 전용 |
| **중간자 도청** | 평문 전송 중 가로채기 | `Secure` + HTTPS 전면 적용(HSTS) |
| **세션 고정** | 공격자가 심은 세션 ID로 로그인 유도 | 로그인 성공 시 **세션 ID 재발급** |
| **서브도메인 유출** | 취약한 서브도메인이 공유 쿠키 노출 | `Domain` 미지정(host-only) |

### 7.2 지켜야 할 원칙

- **민감 정보를 값에 직접 담지 않는다** — 비밀번호·주민번호·개인정보 금지. 쿠키 값은 서버가 조회할 **식별자**여야 한다.
- **유효기간을 반드시 설정한다** — 무기한 쿠키는 탈취 시 무기한 악용된다.
- **최소 권한 범위** — `Path`를 좁히고 `Domain`은 지정하지 않는다.
- **삭제는 서버 상태 기준** — 쿠키 제거 지시와 별개로 서버 측 세션·토큰을 무효화한다.
- **크기·개수 관리** — 쿠키는 매 요청에 실린다. 불필요한 쿠키는 전 요청의 대역폭 낭비다.

---

## 8. 실제 구현 예시

### 8.1 Java (Servlet)

```java
// 발급
Cookie cookie = new Cookie("session_token", token);
cookie.setHttpOnly(true);                    // JS 접근 차단
cookie.setSecure(true);                      // HTTPS 전용
cookie.setPath("/api/auth");                 // 전송 범위 최소화
cookie.setMaxAge(60 * 60 * 24 * 14);         // 14일 (초 단위)
response.addCookie(cookie);
// SameSite는 Servlet API에 없어 헤더로 직접 지정하는 경우가 많다
response.setHeader("Set-Cookie",
    "session_token=" + token + "; HttpOnly; Secure; SameSite=Lax; "
    + "Path=/api/auth; Max-Age=1209600");

// 읽기
Cookie[] cookies = request.getCookies();
if (cookies != null) {
    for (Cookie c : cookies) {
        if ("session_token".equals(c.getName())) { /* c.getValue() */ }
    }
}

// 삭제 — 같은 이름·Path로 Max-Age=0
Cookie del = new Cookie("session_token", "");
del.setPath("/api/auth");
del.setMaxAge(0);
response.addCookie(del);
```

### 8.2 Python (FastAPI)

```python
# 발급
resp.set_cookie(
    "refresh_token", token,
    httponly=True, secure=True, samesite="lax",
    path="/api/auth", max_age=60 * 60 * 24 * 14,
)

# 읽기
token = request.cookies.get("refresh_token")

# 삭제
resp.delete_cookie("refresh_token", path="/api/auth")
```

### 8.3 Rust (axum + axum-extra)

```rust
pub fn build_refresh_cookie(
    token: String, max_age_sec: i64, secure: bool, domain: Option<&str>,
) -> Cookie<'static> {
    let mut b = Cookie::build((REFRESH_COOKIE, token))
        .http_only(true)                                   // JS 접근 차단
        .secure(secure)                                    // 운영 true
        .same_site(SameSite::Lax)                          // CSRF 방어
        .path(COOKIE_PATH)                                 // 전송 범위 최소화
        .max_age(time::Duration::seconds(max_age_sec));    // persistent
    if let Some(d) = domain { b = b.domain(d.to_string()); }
    b.build()
}
```

### 8.4 JavaScript (클라이언트)

```javascript
// non-HttpOnly 쿠키 읽기 — 문자열 하나로 반환된다
document.cookie;                   // "theme=dark; lang=ko"

// 쓰기 — 한 번에 하나씩 대입(기존 쿠키는 지워지지 않음)
document.cookie = "theme=dark; path=/; max-age=3600; samesite=lax";

// 삭제 — 같은 이름·path로 만료를 과거로
document.cookie = "theme=; path=/; max-age=0";

// ⚠️ HttpOnly 쿠키는 여기 보이지 않는다 (설계상 정상)

// 교차 출처 요청에서만 쿠키 포함을 명시해야 한다
fetch("https://api.example.com/refresh", {
  method: "POST",
  credentials: "include",          // axios: withCredentials: true
});
// 서버는 Access-Control-Allow-Credentials: true 로 응답해야 한다
```

---

## 9. 실무 체크리스트

**인증 쿠키 발급 시**
- [ ] `HttpOnly` 지정 — JS 접근 차단
- [ ] `Secure` 지정 — 운영 환경에서 강제되는지 시작 시 검증
- [ ] `SameSite=Lax` 이상 — 해당 엔드포인트가 POST 전용인지 확인
- [ ] `Path`를 인증 경로로 최소화
- [ ] `Domain` 미지정(host-only) — 공유가 꼭 필요한 경우에만 지정
- [ ] `Max-Age` 설정 — 서버 측 토큰 수명과 일치

**운영 점검**
- [ ] 쿠키 값에 민감 정보가 직접 담기지 않았는가
- [ ] 로그아웃 시 **서버 상태 무효화**와 쿠키 제거가 함께 이루어지는가
- [ ] 로그인 성공 시 세션 식별자를 재발급하는가(세션 고정 방지)
- [ ] CDN·게이트웨이가 쿠키를 캐시하거나 제거하지 않는가
- [ ] 불필요한 쿠키로 요청 크기가 커지지 않았는가

**디버깅**
- [ ] DevTools → **Application > Cookies**: 저장 상태·속성 확인
- [ ] DevTools → **Network**: 응답의 `Set-Cookie`, 요청의 `Cookie` 헤더 확인
- [ ] "Only show cookies with an issue" 체크박스로 문제 쿠키 필터링

---

## 부록. 직접 확인해 보기

`cookie-lab.py`를 실행하면 위 내용을 브라우저에서 직접 관찰할 수 있다.

```bash
python3 cookie-lab.py     # http://localhost:8000
```

| 관찰 항목 | 확인 방법 |
|---|---|
| 서버의 지시 | Network 탭 → POST /login 응답의 `Set-Cookie` 3줄 |
| 자동 첨부 | Network 탭 → GET /whoami 요청의 `Cookie` 헤더 (코드는 개입 없음) |
| **HttpOnly의 실체** | 화면의 두 박스 비교 — 서버는 3개 수신, `document.cookie`엔 2개만 |
| 삭제의 실체 | 로그아웃 응답의 `Set-Cookie: session_token=; Max-Age=0` |
| 세션 vs 영속 | 브라우저 완전 종료 후 재접속 → `temp` 소멸, `theme` 생존 |

---

## 참고 자료

- RFC 6265 — HTTP State Management Mechanism: https://www.rfc-editor.org/rfc/rfc6265
- RFC 6265bis (SameSite 등 최신 초안): https://datatracker.ietf.org/doc/draft-ietf-httpbis-rfc6265bis/
- MDN — HTTP cookies: https://developer.mozilla.org/ko/docs/Web/HTTP/Cookies
- OWASP — Session Management Cheat Sheet: https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html
- 사내 문서 — JWT 기술 보고서 7.3절(그림 8: 쿠키의 동작 원리)
