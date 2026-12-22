pub mod calc;
pub mod owner;
pub mod tools;

/// A response, independent of the HTTP library so routing is testable
/// natively.
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub cache: &'static str,
    pub body: String,
}

const PAGE: &str = include_str!("../web/index.html");
const CSS: &str = include_str!("../web/app.css");
const JS: &str = include_str!("../web/app.js");

/// `client_ip` is Cloudflare's `CF-Connecting-IP` header. It is only echoed
/// back to that same visitor, never logged or stored.
pub fn route(method: &str, path: &str, query: Option<&str>, client_ip: Option<&str>) -> Reply {
    if method != "GET" && method != "HEAD" {
        return json(405, "no-store", serde_json::json!({"error": "Only GET is supported."}));
    }
    match path {
        // no-cache: Cloudflare stretches max-age to a day; assets carry ?v=<version>
        "/" => text(200, "text/html; charset=utf-8", "no-cache", &PAGE.replace("VERSION", env!("CARGO_PKG_VERSION"))),
        "/app.css" => text(200, "text/css; charset=utf-8", "public, max-age=300", CSS),
        "/app.js" => text(200, "text/javascript; charset=utf-8", "public, max-age=300", JS),
        "/healthz" => text(200, "text/plain; charset=utf-8", "no-store", "ok\n"),
        "/api/v1/calc" => {
            let q = query.and_then(|q| param(q, "q")).unwrap_or_default();
            let split = query.and_then(|q| param(q, "split"));
            answer(calc::calc(&q, split.as_deref()), "public, max-age=86400")
        }
        "/api/v1/contains" => {
            let get = |k| query.and_then(|q| param(q, k)).unwrap_or_default();
            answer(tools::contains(&get("net"), &get("ip")), "public, max-age=86400")
        }
        "/api/v1/summarize" => {
            let q = query.and_then(|q| param(q, "q")).unwrap_or_default();
            answer(tools::summarize(&q), "public, max-age=86400")
        }
        // main.rs answers valid lookups (wasm only, it needs the network);
        // here only the input check, so the error path stays testable.
        "/api/v1/owner" => match owner::target(&query.and_then(|q| param(q, "q")).unwrap_or_default()) {
            Err(e) => json(400, "public, max-age=86400", serde_json::json!({"error": e})),
            Ok(_) => json(501, "no-store", serde_json::json!({"error": "Owner lookups only run in the Wasm build."})),
        },
        "/api/v1/me" => match client_ip {
            Some(ip) => answer(calc::calc(ip, None), "private, no-store"),
            None => json(404, "no-store", serde_json::json!({"error": "Your IP is only known through the public site."})),
        },
        _ => json(404, "public, max-age=300", serde_json::json!({"error": "Not found."})),
    }
}

/// The address `/api/v1/owner` should look up, if the request is a valid one.
pub fn owner_ip(path: &str, query: Option<&str>) -> Option<std::net::IpAddr> {
    (path == "/api/v1/owner").then(|| owner::target(&query.and_then(|q| param(q, "q")).unwrap_or_default()).ok()).flatten()
}

/// Reply for a finished lookup: `fetched` is ipinfo.io's HTTP status and body,
/// or Err when it could not be reached. Upstream failures are 502, never cached.
pub fn owner_reply(ip: std::net::IpAddr, fetched: Result<(u16, String), ()>) -> Reply {
    let r = fetched
        .map_err(|_| "Could not reach the lookup service (ipinfo.io). Try again later.".to_string())
        .and_then(|(status, body)| owner::answer(ip, status, &body));
    match r {
        Ok(v) => json(200, "public, max-age=86400", v),
        Err(e) => json(502, "no-store", serde_json::json!({"error": e})),
    }
}

fn answer(r: Result<serde_json::Value, String>, cache: &'static str) -> Reply {
    match r {
        Ok(v) => json(200, cache, v),
        Err(e) => json(400, "public, max-age=86400", serde_json::json!({"error": e})),
    }
}

fn json(status: u16, cache: &'static str, v: serde_json::Value) -> Reply {
    Reply { status, content_type: "application/json", cache, body: v.to_string() }
}

fn text(status: u16, content_type: &'static str, cache: &'static str, body: &str) -> Reply {
    Reply { status, content_type, cache, body: body.to_string() }
}

/// First value of `key` in a query string, percent-decoded (`+` = space).
fn param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (k == key).then(|| decode(v))
    })
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() => {
                let hex = |c: u8| (c as char).to_digit(16).unwrap() as u8;
                out.push(hex(b[i + 1]) << 4 | hex(b[i + 2]));
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        assert_eq!(route("GET", "/", None, None).status, 200);
        assert!(route("GET", "/", None, None).body.contains(concat!("/app.js?v=", env!("CARGO_PKG_VERSION"))));
        assert_eq!(route("GET", "/healthz", None, None).body, "ok\n");
        assert_eq!(route("POST", "/", None, None).status, 405);
        assert_eq!(route("GET", "/nope", None, None).status, 404);
        let r = route("GET", "/api/v1/calc", Some("q=2001%3Adb8%3A%3A1%2F64"), None);
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.body.contains("2001:db8::/64"));
        let r = route("GET", "/api/v1/calc", Some("q=10.0.0.0%2F22&split=24"), None);
        assert!(r.body.contains("10.0.3.0/24"), "{}", r.body);
        assert_eq!(route("GET", "/api/v1/calc", Some("q=10.0.0.0%2F22&split=21"), None).status, 400);
        assert_eq!(route("GET", "/api/v1/calc", Some("q=nope"), None).status, 400);
        assert_eq!(route("GET", "/api/v1/calc", None, None).status, 400);
        let r = route("GET", "/api/v1/contains", Some("net=10.0.0.0%2F22&ip=10.0.1.77"), None);
        assert!(r.body.contains("\"inside\""), "{}", r.body);
        assert_eq!(route("GET", "/api/v1/contains", Some("net=10.0.0.0%2F22"), None).status, 400);
        let r = route("GET", "/api/v1/summarize", Some("q=10.0.0.0%2F24%2C10.0.1.0%2F24"), None);
        assert!(r.body.contains("10.0.0.0/23"), "{}", r.body);
        assert_eq!(route("GET", "/api/v1/me", None, None).status, 404);
        assert_eq!(route("GET", "/api/v1/owner", Some("q=10.0.0.1"), None).status, 400);
        assert_eq!(route("GET", "/api/v1/owner", Some("q=fd00%3A%3A1"), None).status, 400);
        assert_eq!(route("GET", "/api/v1/owner", Some("q=8.8.8.8"), None).status, 501);
        assert_eq!(owner_ip("/api/v1/owner", Some("q=2606%3A4700%3A%3A1111")).unwrap().to_string(), "2606:4700::1111");
        assert_eq!(owner_ip("/api/v1/owner", Some("q=192.168.0.1")), None);
        assert_eq!(owner_ip("/api/v1/calc", Some("q=8.8.8.8")), None);
        let ip = "8.8.8.8".parse().unwrap();
        let r = owner_reply(ip, Ok((200, r#"{"org":"AS15169 Google LLC"}"#.into())));
        assert_eq!((r.status, r.cache), (200, "public, max-age=86400"));
        let r = owner_reply(ip, Err(()));
        assert_eq!((r.status, r.cache), (502, "no-store"));
        assert_eq!(owner_reply(ip, Ok((429, String::new()))).status, 502);
        let r = route("GET", "/api/v1/me", None, Some("2001:db8::1"));
        assert_eq!(r.status, 200);
        assert_eq!(r.cache, "private, no-store");
    }

    #[test]
    fn decoding() {
        assert_eq!(decode("10.0.0.0%2F8"), "10.0.0.0/8");
        assert_eq!(decode("a+b"), "a b");
        assert_eq!(decode("%zz%"), "%zz%");
        assert_eq!(decode("%4"), "%4");
        assert_eq!(param("x=1&q=fe80%3A%3A1", "q").as_deref(), Some("fe80::1"));
        assert_eq!(param("x=1", "q"), None);
    }
}
