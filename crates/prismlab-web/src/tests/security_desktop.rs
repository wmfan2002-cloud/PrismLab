use super::*;
use axum::{Router, body::Body, middleware};
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

fn fixture() -> (Router, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let router = Router::new()
        .fallback(move || {
            let observed = observed.clone();
            async move {
                observed.fetch_add(1, Ordering::SeqCst);
                StatusCode::OK
            }
        })
        .layer(middleware::from_fn_with_state(
            Security {
                host: "127.0.0.1:3847".into(),
                origin: "http://127.0.0.1:3847".into(),
                token: Arc::new("desktop-test-token".into()),
            },
            protect,
        ));
    (router, calls)
}

async fn send(router: &Router, method: &str, path: &str, headers: &[(&str, &str)]) -> Response {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1:3847");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn desktop_preflight_terminates_before_admission_and_echoes_exact_origin() {
    let (router, calls) = fixture();
    for origin in DESKTOP_ORIGINS {
        for method in ["GET", "POST", "PUT", "DELETE", "HEAD"] {
            let response = send(
                &router,
                "OPTIONS",
                "/api/v1/events",
                &[
                    ("origin", origin),
                    ("sec-fetch-site", "cross-site"),
                    ("access-control-request-method", method),
                    (
                        "access-control-request-headers",
                        "authorization, content-type, last-event-id, if-none-match",
                    ),
                    ("access-control-request-private-network", "true"),
                ],
            )
            .await;
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            let headers = response.headers();
            assert_eq!(headers["access-control-allow-origin"], origin);
            assert_eq!(headers["access-control-allow-methods"], CORS_METHODS);
            assert_eq!(headers["access-control-allow-headers"], CORS_HEADERS);
            assert_eq!(headers["access-control-max-age"], "600");
            assert_eq!(headers["access-control-allow-private-network"], "true");
            assert_eq!(
                headers["vary"],
                "Origin, Access-Control-Request-Method, Access-Control-Request-Headers"
            );
            assert!(!headers.contains_key("access-control-allow-credentials"));
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn desktop_requests_require_bearer_and_expose_file_headers() {
    let (router, _) = fixture();
    for origin in DESKTOP_ORIGINS {
        let response = send(
            &router,
            "GET",
            "/api/v1/events",
            &[
                ("origin", origin),
                ("sec-fetch-site", "cross-site"),
                ("authorization", "Bearer desktop-test-token"),
            ],
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["access-control-allow-origin"], origin);
        assert_eq!(
            response.headers()["access-control-expose-headers"],
            CORS_EXPOSE
        );
        assert_eq!(response.headers()["vary"], "Origin");
        assert!(
            !response
                .headers()
                .contains_key("access-control-allow-credentials")
        );
        for token in ["", "Bearer incorrect", "Bearer desktop-test-token-extra"] {
            assert_eq!(
                send(
                    &router,
                    "GET",
                    "/api/v1/events",
                    &[
                        ("origin", origin),
                        ("sec-fetch-site", "cross-site"),
                        ("authorization", token)
                    ]
                )
                .await
                .status(),
                StatusCode::UNAUTHORIZED
            );
        }
    }
}

#[tokio::test]
async fn desktop_exceptions_do_not_weaken_browser_bridge_or_host_checks() {
    let (router, calls) = fixture();
    for origin in [
        "http://evil.example",
        "null",
        "http://tauri.localhost.evil.example",
        "http://tauri.localhost:80",
        "http://tauri.localhost/",
    ] {
        for method in ["GET", "OPTIONS"] {
            let response = send(
                &router,
                method,
                "/api/v1/events",
                &[
                    ("origin", origin),
                    ("sec-fetch-site", "cross-site"),
                    ("authorization", "Bearer desktop-test-token"),
                    ("access-control-request-method", "GET"),
                ],
            )
            .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert!(
                !response
                    .headers()
                    .contains_key("access-control-allow-origin")
            );
        }
    }
    for path in ["/api/bridge/v1", "/api/v10/events", "/index.html"] {
        assert_eq!(
            send(
                &router,
                "OPTIONS",
                path,
                &[
                    ("origin", DESKTOP_ORIGINS[0]),
                    ("access-control-request-method", "GET")
                ]
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send(
                &router,
                "GET",
                path,
                &[
                    ("origin", DESKTOP_ORIGINS[0]),
                    ("authorization", "Bearer desktop-test-token")
                ]
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );
    }
    for method in ["PATCH", "CONNECT", "OPTIONS", "get"] {
        assert_eq!(
            send(
                &router,
                "OPTIONS",
                "/api/v1/events",
                &[
                    ("origin", DESKTOP_ORIGINS[0]),
                    ("access-control-request-method", method)
                ]
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );
    }
    for extra in [
        ("host", "evil.example"),
        ("sec-fetch-site", "same-site"),
        ("origin", "null"),
    ] {
        assert_eq!(
            send(
                &router,
                "OPTIONS",
                "/api/v1/events",
                &[
                    ("origin", DESKTOP_ORIGINS[0]),
                    ("access-control-request-method", "GET"),
                    extra
                ]
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        send(
            &router,
            "GET",
            "/api/v1/events",
            &[
                ("sec-fetch-site", "cross-site"),
                ("authorization", "Bearer desktop-test-token")
            ]
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        send(
            &router,
            "GET",
            "/api/v1/events",
            &[("authorization", "Bearer desktop-test-token")]
        )
        .await
        .status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn only_sandbox_iframe_navigation_can_cross_sites_without_origin() {
    let (router, _) = fixture();
    assert_eq!(
        send(
            &router,
            "GET",
            "/sandbox/html/render",
            &[
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-dest", "iframe")
            ]
        )
        .await
        .status(),
        StatusCode::OK
    );
    for (method, dest) in [("GET", "document"), ("POST", "iframe"), ("GET", "empty")] {
        assert_eq!(
            send(
                &router,
                method,
                "/sandbox/html/render",
                &[("sec-fetch-site", "cross-site"), ("sec-fetch-dest", dest)]
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        send(
            &router,
            "GET",
            "/api/bridge/v1",
            &[
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-dest", "iframe")
            ]
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn token_comparison_requires_every_byte_and_length() {
    assert!(token_matches("abc", "abc"));
    for other in ["", "ab", "abcd", "xbc", "abx"] {
        assert!(!token_matches(other, "abc"));
    }
}
