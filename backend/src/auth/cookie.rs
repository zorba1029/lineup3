//! refresh 토큰 httpOnly 쿠키 빌더. 속성은 PLAN2.md ADR-2 (verbatim).

use axum_extra::extract::cookie::{Cookie, SameSite};

pub const REFRESH_COOKIE: &str = "refresh_token";
const COOKIE_PATH: &str = "/api/v1/auth";

pub fn build_refresh_cookie(
    token: String, max_age_sec: i64, secure: bool, domain: Option<&str>,
) -> Cookie<'static> {
    let mut b = Cookie::build((REFRESH_COOKIE, token))
        .http_only(true)
        .secure(secure)
        .same_site(SameSite::Lax)
        .path(COOKIE_PATH)
        .max_age(time::Duration::seconds(max_age_sec));
    if let Some(d) = domain {
        b = b.domain(d.to_string());
    }
    b.build()
}

/// 로그아웃/거부 시 즉시 만료 쿠키 (make_removal이 Max-Age=0 + 과거 Expires 설정).
pub fn clear_refresh_cookie(secure: bool, domain: Option<&str>) -> Cookie<'static> {
    let mut b = Cookie::build((REFRESH_COOKIE, ""))
        .http_only(true)
        .secure(secure)
        .same_site(SameSite::Lax)
        .path(COOKIE_PATH);
    if let Some(d) = domain {
        b = b.domain(d.to_string());
    }
    let mut c = b.build();
    c.make_removal();
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_cookie_has_mandated_attributes() {
        let c = build_refresh_cookie("tok".into(), 3600, false, None);
        let s = c.to_string();
        assert!(s.contains("refresh_token=tok"));
        assert!(s.contains("HttpOnly"));
        assert!(s.contains("SameSite=Lax"));
        assert!(s.contains("Path=/api/v1/auth"));
        assert!(s.contains("Max-Age=3600"));
        assert!(!s.contains("Secure"));
    }

    #[test]
    fn secure_and_domain_applied() {
        let c = build_refresh_cookie("t".into(), 60, true, Some(".example.com"));
        let s = c.to_string();
        assert!(s.contains("Secure"));
        assert!(s.contains("Domain=example.com") || s.contains("Domain=.example.com"));
    }

    #[test]
    fn clear_cookie_expires_immediately() {
        let s = clear_refresh_cookie(false, None).to_string();
        assert!(s.contains("Max-Age=0"));
    }
}
