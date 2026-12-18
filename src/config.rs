//! Configuration from environment variables. The names are the same as in the original.

/// Holds secrets, so it deliberately has no `Debug`.
#[derive(Clone, Default)]
pub struct Config {
    /// KARAKEEP_BASE_URL + KARAKEEP_API_PATH.
    pub karakeep_origin: String,
    pub token: String,
    pub username: String,
    pub password: String,
    pub page_size: usize,
    pub service_origin: String,
    pub listen_addr: String,
    /// DASHBOARD_TOKEN, for /api/dashboard.
    pub dashboard_token: String,
}

pub fn load(lookup: &dyn Fn(&str) -> Option<String>) -> Result<Config, String> {
    let getenv = |k: &str| lookup(k).unwrap_or_default();
    let mut errs: Vec<String> = Vec::new();
    let mut need = |key: &str| {
        let v = getenv(key);
        if v.is_empty() {
            errs.push(format!("{key} is missing"));
        }
        v
    };
    let token = need("KARAKEEP_API_TOKEN");
    let username = need("OPDS_USERNAME");
    let password = need("OPDS_PASSWORD");
    let base = need("KARAKEEP_BASE_URL");
    if username.contains(':') {
        // Basic authentication separates the user name from the password with the first colon.
        errs.push("OPDS_USERNAME must not contain ':'".into());
    }
    let mut cfg = Config {
        token,
        username,
        password,
        page_size: 50,
        listen_addr: getenv("LISTEN_ADDR"),
        dashboard_token: getenv("DASHBOARD_TOKEN").trim().to_string(),
        ..Config::default()
    };
    if !cfg.dashboard_token.is_empty() && cfg.dashboard_token.len() < 16 {
        errs.push("DASHBOARD_TOKEN must be at least 16 characters (e.g. openssl rand -hex 32)".into());
    }
    if cfg.listen_addr.is_empty() {
        cfg.listen_addr = ":8000".into();
    }

    let base = http_origin(&base).unwrap_or_else(|e| {
        errs.push(format!("KARAKEEP_BASE_URL: {e}"));
        String::new()
    });
    let api_path = match lookup("KARAKEEP_API_PATH") {
        // Set but empty means no path.
        Some(v) => match v.trim().trim_matches('/') {
            "" => String::new(),
            t => format!("/{t}"),
        },
        None => "/api/v1".into(),
    };
    cfg.karakeep_origin = base + &api_path;

    let size = getenv("OPDS_PAGE_SIZE");
    if !size.trim().is_empty() {
        match size.trim().parse::<i64>() {
            Ok(n @ 1..=200) => cfg.page_size = n as usize,
            _ => errs.push("OPDS_PAGE_SIZE must be an integer from 1 to 200".into()),
        }
    }
    let service = getenv("SERVICE_BASE_URL");
    if !service.trim().is_empty() {
        match http_origin(&service) {
            Ok(v) => cfg.service_origin = v,
            Err(e) => errs.push(format!("SERVICE_BASE_URL: {e}")),
        }
    }
    if errs.is_empty() { Ok(cfg) } else { Err(errs.join("; ")) }
}

/// Validates an http(s) URL and strips trailing slashes. A URL without a scheme (like
/// 127.0.0.1:3000 in the original's example) gets http://.
fn http_origin(v: &str) -> Result<String, String> {
    let v = v.trim();
    if v.is_empty() {
        return Ok(String::new());
    }
    let v = if v.contains("://") { v.to_string() } else { format!("http://{v}") };
    let u = reqwest::Url::parse(&v).map_err(|e| e.to_string())?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none_or(str::is_empty) {
        return Err(format!("{v:?} is not an http(s) URL"));
    }
    Ok(u.as_str().trim_end_matches('/').to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Result<Config, String> {
        let mut m: HashMap<String, String> = [
            ("KARAKEEP_BASE_URL", "http://karakeep:3000/"),
            ("KARAKEEP_API_TOKEN", "t"),
            ("OPDS_USERNAME", "u"),
            ("OPDS_PASSWORD", "p"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        for (k, v) in pairs {
            m.insert(k.to_string(), v.to_string());
        }
        load(&|k| m.get(k).cloned())
    }

    #[test]
    fn defaults_and_values() {
        let cfg = env(&[]).unwrap();
        assert_eq!(cfg.karakeep_origin, "http://karakeep:3000/api/v1");
        assert_eq!((cfg.page_size, cfg.listen_addr.as_str(), cfg.service_origin.as_str()), (50, ":8000", ""));
        let cfg = env(&[("KARAKEEP_API_PATH", ""), ("KARAKEEP_BASE_URL", "127.0.0.1:3000")]).unwrap();
        assert_eq!(cfg.karakeep_origin, "http://127.0.0.1:3000");
        let cfg = env(&[
            ("KARAKEEP_API_PATH", "/x/y/"),
            ("SERVICE_BASE_URL", "https://opds.example.com/"),
            ("OPDS_PAGE_SIZE", "200"),
        ])
        .unwrap();
        assert_eq!(cfg.karakeep_origin, "http://karakeep:3000/x/y");
        assert_eq!(cfg.service_origin, "https://opds.example.com");
        assert_eq!(cfg.page_size, 200);
    }

    #[test]
    fn errors() {
        for bad in [
            ("OPDS_PAGE_SIZE", "0"),
            ("OPDS_PAGE_SIZE", "201"),
            ("OPDS_PASSWORD", ""),
            ("KARAKEEP_BASE_URL", "ftp://x"),
            ("SERVICE_BASE_URL", "not a url://"),
            ("DASHBOARD_TOKEN", "too-short"),
            ("OPDS_USERNAME", "a:b"),
        ] {
            assert!(env(&[bad]).is_err_and(|e| e.contains(bad.0)), "{bad:?}");
        }
    }
}
