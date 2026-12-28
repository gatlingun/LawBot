//! A server on localhost is still reachable from any web page the user opens.
//! Two checks keep other sites out:
//! - Host must be a local name, which stops DNS rebinding.
//! - Changes need a custom header, which other origins can't send without a
//!   CORS preflight that this server never approves.
use axum::extract::Request;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

pub const HEADER: &str = "x-lawbot";

fn local(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    matches!(name, "localhost" | "127.0.0.1" | "::1")
}

pub async fn guard(req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    if !local(host) {
        return (StatusCode::FORBIDDEN, "Open this app at http://localhost").into_response();
    }
    let reads = matches!(*req.method(), Method::GET | Method::HEAD);
    if !reads && !req.headers().contains_key(HEADER) {
        return (StatusCode::FORBIDDEN, "Missing request header").into_response();
    }
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; style-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::local;

    #[test]
    fn only_local_hosts() {
        for ok in ["localhost:4180", "127.0.0.1", "[::1]:4180"] {
            assert!(local(ok), "{ok}");
        }
        for bad in [
            "evil.com",
            "localhost.evil.com",
            "127.0.0.1.evil.com:80",
            "",
        ] {
            assert!(!local(bad), "{bad}");
        }
    }
}
