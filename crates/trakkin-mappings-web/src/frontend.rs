use axum::{Router, extract::Request, routing::get};
use rust_embed::{Embed, EmbeddedFile};
use trakkin_web::{Frontend, PublicUrl};

use crate::state::WebState;

#[derive(Embed)]
#[folder = "../../frontend/"]
#[include = "build/**"]
struct Assets;

pub(crate) fn mount(router: Router<WebState>, public_url: &PublicUrl) -> Router<WebState> {
    let frontend = Frontend::new(public_url, asset).expect("bundled index.html");
    router.fallback(get(async move |request: Request| {
        frontend.serve(
            asset_name(request.uri().path()),
            request.method(),
            request.headers(),
        )
    }))
}

fn asset(name: &str) -> Option<EmbeddedFile> {
    Assets::get(&format!("build/{name}"))
}

fn asset_name(path: &str) -> &str {
    match path {
        "/"
        | "/entry"
        | "/sources"
        | "/changelog"
        | "/contribute"
        | "/contribute/not-mapped"
        | "/contribute/partly-mapped"
        | "/admin"
        | "/changes"
        | "/changes/preview"
        | "/changes/submitted"
        | "/changes/review" => "index.html",
        path => path.trim_start_matches('/'),
    }
}

#[cfg(test)]
mod tests {
    use axum::{
        body::to_bytes,
        http::{HeaderMap, Method, StatusCode, Uri, header},
        response::Response,
    };
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    use sha2::{Digest, Sha256};

    use super::*;

    fn frontend(prefix: &str) -> Frontend {
        let public = PublicUrl::parse(&format!("https://example.test{prefix}")).unwrap();
        Frontend::new(&public, asset).unwrap()
    }

    fn get(index: &Frontend, path: &str, headers: HeaderMap) -> Response {
        let uri: Uri = path.parse().unwrap();
        index.serve(asset_name(uri.path()), &Method::GET, &headers)
    }

    #[tokio::test]
    async fn serves_the_application_on_deep_links_but_not_unknown_api_or_asset_paths() {
        let index = frontend("/test/nested");
        for path in [
            "/",
            "/index.html",
            "/changes/review",
            "/contribute/not-mapped?q=sky",
            "/entry?reference=demo",
        ] {
            let response = get(&index, path, HeaderMap::new());
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CONTENT_TYPE], "text/html");
            let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            let html = std::str::from_utf8(&body).unwrap();
            assert!(html.contains("/test/nested/_app/"));
            let script = html
                .split_once("<script>")
                .unwrap()
                .1
                .split_once("</script>")
                .unwrap()
                .0;
            let hash = BASE64_STANDARD.encode(Sha256::digest(script));
            assert!(html.contains(&format!("'sha256-{hash}'")));
        }
        for path in ["/api/missing", "/_app/missing.js", "/contribute/missing"] {
            assert_eq!(
                get(&index, path, HeaderMap::new()).status(),
                StatusCode::NOT_FOUND
            );
        }
    }

    #[tokio::test]
    async fn revalidates_cached_assets_by_content() {
        let index = frontend("");
        let file = Assets::iter()
            .find(|name| name.starts_with("build/_app/immutable/") && name.ends_with(".js"))
            .unwrap();
        let script = file.strip_prefix("build/").unwrap();
        let path = format!("/{script}");
        let response = get(&index, &path, HeaderMap::new());
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            response.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .ends_with("javascript")
        );
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        let tag = response.headers()[header::ETAG].clone();
        let head = index.serve(script, &Method::HEAD, &HeaderMap::new());
        assert_eq!(
            head.headers()[header::CONTENT_LENGTH],
            response.headers()[header::CONTENT_LENGTH]
        );
        assert!(to_bytes(head.into_body(), 0).await.unwrap().is_empty());
        let mut request = HeaderMap::new();
        request.insert(
            header::IF_NONE_MATCH,
            format!("W/{}", tag.to_str().unwrap()).parse().unwrap(),
        );
        let cached = get(&index, &path, request.clone());
        assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(cached.headers()[header::ETAG], tag);
        assert!(to_bytes(cached.into_body(), 0).await.unwrap().is_empty());
        let other = get(&index, "/", request);
        assert_eq!(other.status(), StatusCode::OK);
        assert_eq!(other.headers()[header::CACHE_CONTROL], "no-cache");
        assert_ne!(other.headers()[header::ETAG], tag);
        let mut cached = HeaderMap::new();
        cached.insert(header::IF_NONE_MATCH, other.headers()[header::ETAG].clone());
        assert_eq!(
            get(&index, "/", cached.clone()).status(),
            StatusCode::NOT_MODIFIED
        );
        let moved = get(&frontend("/other"), "/", cached);
        assert_eq!(moved.status(), StatusCode::OK);
        assert_ne!(moved.headers()[header::ETAG], other.headers()[header::ETAG]);
    }
}
