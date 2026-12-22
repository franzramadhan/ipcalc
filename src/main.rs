#[cfg(target_arch = "wasm32")]
use wstd::http::{Error, Method, Request, Response, body::Body};

const CSP: &str = "default-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

#[cfg(target_arch = "wasm32")]
#[wstd::http_server]
async fn main(request: Request<Body>) -> Result<Response<Body>, Error> {
    let ip = request.headers().get("cf-connecting-ip").and_then(|v| v.to_str().ok());
    let get = matches!(request.method(), &Method::GET | &Method::HEAD);
    let r = match ipcalc::owner_ip(request.uri().path(), request.uri().query()).filter(|_| get) {
        Some(target) => ipcalc::owner_reply(target, lookup(target).await),
        None => ipcalc::route(request.method().as_str(), request.uri().path(), request.uri().query(), ip),
    };
    let body = if request.method() == Method::HEAD { String::new() } else { r.body };
    Ok(Response::builder()
        .status(r.status)
        .header("content-type", r.content_type)
        .header("cache-control", r.cache)
        .header("content-security-policy", CSP)
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .body(body.into())?)
}

/// The component's only outbound call: ipinfo.io for `/api/v1/owner`.
#[cfg(target_arch = "wasm32")]
async fn lookup(target: std::net::IpAddr) -> Result<(u16, String), ()> {
    use wstd::{http::Client, time::Duration};
    let mut client = Client::new();
    client.set_connect_timeout(Duration::from_secs(3));
    client.set_first_byte_timeout(Duration::from_secs(5));
    let req = Request::get(ipcalc::owner::url(target)).header("accept", "application/json").body(Body::empty()).map_err(|_| ())?;
    let mut res = client.send(req).await.map_err(|_| ())?;
    let status = res.status().as_u16();
    let body = res.body_mut().str_contents().await.map_err(|_| ())?.to_string();
    Ok((status, body))
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    let _ = CSP;
    eprintln!("ipcalc is a wasi:http component: build it with ./build.sh and run it with `wasmtime serve -Scli ipcalc.wasm`");
    std::process::exit(1);
}
