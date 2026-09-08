//! 환경 변수 로딩. `.env` 파일이 있으면 미리 dotenvy로 import 되어 있다고 가정.

use anyhow::Context;

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub jwt_secret: String,
    pub jwt_access_ttl_sec: i64,
    pub jwt_refresh_ttl_sec: i64,
    pub bind_addr: String,
    pub cors_origin: String,
    pub redis_url: String,
    pub cookie_secure: bool,
    pub cookie_domain: Option<String>,
    /// 서버 프로세스 안에서 expire 루프를 돌릴지. k8s에서는 false로 두고 CronJob(`--bin expire`)이 담당.
    pub expire_task: bool,
}

pub fn load() -> anyhow::Result<Config> {
    Ok(Config {
        database_url: std::env::var("DATABASE_URL").context("DATABASE_URL not set")?,
        jwt_secret: std::env::var("JWT_SECRET").context("JWT_SECRET not set")?,
        jwt_access_ttl_sec: parse_or("JWT_ACCESS_TTL_SEC", 900),
        jwt_refresh_ttl_sec: parse_or("JWT_REFRESH_TTL_SEC", 2_592_000),
        bind_addr: std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into()),
        cors_origin: std::env::var("CORS_ORIGIN").unwrap_or_else(|_| "http://localhost:5173".into()),
        redis_url: std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into()),
        cookie_secure: parse_or("COOKIE_SECURE", false),
        cookie_domain: std::env::var("COOKIE_DOMAIN").ok().filter(|s| !s.is_empty()),
        expire_task: parse_or("EXPIRE_TASK", true),
    })
}

fn parse_or<T: std::str::FromStr>(key: &str, default: T) -> T {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::parse_or;

    // 키 이름을 유일하게 잡아 다른 테스트와 env가 겹치지 않게 한다.
    #[test]
    fn parse_or_bool_uses_default_when_unset() {
        std::env::remove_var("LINENB_TEST_FLAG_UNSET");
        assert!(parse_or("LINENB_TEST_FLAG_UNSET", true));
        assert!(!parse_or("LINENB_TEST_FLAG_UNSET", false));
    }

    #[test]
    fn parse_or_bool_reads_false_and_true() {
        std::env::set_var("LINENB_TEST_FLAG_FALSE", "false");
        std::env::set_var("LINENB_TEST_FLAG_TRUE", "true");
        assert!(!parse_or("LINENB_TEST_FLAG_FALSE", true));
        assert!(parse_or("LINENB_TEST_FLAG_TRUE", false));
    }

    #[test]
    fn parse_or_bool_falls_back_on_garbage() {
        std::env::set_var("LINENB_TEST_FLAG_GARBAGE", "yes");
        assert!(parse_or("LINENB_TEST_FLAG_GARBAGE", true));
    }

    #[test]
    fn load_reads_expire_task_switch() {
        std::env::set_var("DATABASE_URL", "mysql://x");
        std::env::set_var("JWT_SECRET", "s");
        std::env::set_var("EXPIRE_TASK", "false");
        let cfg = super::load().unwrap();
        assert!(!cfg.expire_task);
    }
}
