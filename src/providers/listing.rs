use axum::http::StatusCode;
use chrono::{Datelike, NaiveDate};
use serde::Deserialize;

use crate::error::AppError;
use crate::fetch::FetchService;
use crate::model::SearchResponse;
use crate::util::is_valid_id;

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    pub page: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct IdPageQuery {
    pub id: String,
    pub page: Option<String>,
}

pub fn parse_page(raw: Option<&str>) -> u32 {
    raw.and_then(|p| p.trim().parse::<u32>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(1)
}

pub fn paged(first: String, page: u32) -> String {
    if page <= 1 {
        first
    } else {
        format!("{first}/{}", page - 1)
    }
}

pub fn with_page(url: String, page: u32) -> String {
    if page <= 1 {
        url
    } else if url.contains('?') {
        format!("{url}&page={page}")
    } else {
        format!("{url}?page={page}")
    }
}

pub fn previous_month(today: NaiveDate) -> String {
    if today.month() == 1 {
        format!("{}-12", today.year() - 1)
    } else {
        format!("{}-{:02}", today.year(), today.month() - 1)
    }
}

pub fn finish_list(
    page: u32,
    empty_first_page_is_error: bool,
    result: Result<SearchResponse, AppError>,
    source: &str,
) -> Result<SearchResponse, AppError> {
    match result {
        Err(AppError::Upstream { status, .. }) if page > 1 && status == StatusCode::NOT_FOUND => {
            Ok(SearchResponse {
                success: true,
                data: Vec::new(),
                source: source.to_string(),
            })
        }
        Ok(res) if page == 1 && empty_first_page_is_error && res.data.is_empty() => {
            Err(AppError::Scraper("No result found".to_string()))
        }
        other => other,
    }
}

/// For sites that answer a search without results with a 404 on the first page too.
pub fn empty_on_not_found(
    result: Result<SearchResponse, AppError>,
    source: &str,
) -> Result<SearchResponse, AppError> {
    match result {
        Err(AppError::Upstream { status, .. }) if status == StatusCode::NOT_FOUND => {
            Ok(SearchResponse {
                success: true,
                data: Vec::new(),
                source: source.to_string(),
            })
        }
        other => other,
    }
}

pub async fn fetch_list<F>(
    fetch: &FetchService,
    url: &str,
    page: u32,
    empty_first_page_is_error: bool,
    parse: F,
) -> Result<SearchResponse, AppError>
where
    F: FnOnce(&[u8]) -> Result<SearchResponse, AppError>,
{
    let cache_key = format!("v2:list:{url}");
    let result = fetch.fetch_parsed(&cache_key, url, parse).await;
    finish_list(page, empty_first_page_is_error, result, url)
}

pub fn is_valid_path_id(id: &str, kinds: &[&str]) -> bool {
    if !is_valid_id(id) || id.starts_with('/') {
        return false;
    }
    let mut segments = id.split('/');
    segments.next().is_some_and(|kind| kinds.contains(&kind))
        && segments.next().is_some_and(|slug| !slug.is_empty())
}

pub fn is_alnum_token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Canonical `{head}/{slug}` id for `video<id>/…/{slug}` hrefs, `head_ok` accepting the first
/// segment. Both sites redirect any slug to the real one, so characters `is_valid_id`
/// rejects (trailing or doubled dots, spaces) are replaced instead of kept.
pub fn canonical_video_id(href: &str, head_ok: impl Fn(&str) -> bool) -> Option<String> {
    let mut segments = href.trim_matches('/').split('/');
    let head = segments.next().filter(|s| head_ok(s))?;
    let slug: String = segments
        .next_back()?
        .trim_end_matches('.')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if slug.is_empty() {
        return None;
    }
    Some(format!("{head}/{slug}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Uploader, VideoDetails};

    fn empty() -> SearchResponse {
        SearchResponse {
            success: true,
            data: Vec::new(),
            source: "s".to_string(),
        }
    }

    fn upstream(code: u16) -> AppError {
        AppError::Upstream {
            status: StatusCode::from_u16(code).unwrap(),
            url: "u".to_string(),
        }
    }

    #[test]
    fn parse_page_defaults_to_one() {
        assert_eq!(parse_page(None), 1);
        assert_eq!(parse_page(Some("0")), 1);
        assert_eq!(parse_page(Some("x")), 1);
        assert_eq!(parse_page(Some("3")), 3);
    }

    #[test]
    fn finish_list_past_last_page_is_empty_ok() {
        let res = finish_list(2, true, Err(upstream(404)), "s").unwrap();
        assert!(res.data.is_empty());
        assert!(res.success);
        assert_eq!(res.source, "s");
    }

    #[test]
    fn finish_list_first_page_404_is_error() {
        assert!(finish_list(1, true, Err(upstream(404)), "s").is_err());
    }

    #[test]
    fn finish_list_empty_first_page() {
        assert!(matches!(
            finish_list(1, true, Ok(empty()), "s"),
            Err(AppError::Scraper(_))
        ));
        assert!(
            finish_list(1, false, Ok(empty()), "s")
                .unwrap()
                .data
                .is_empty()
        );
        assert!(
            finish_list(2, true, Ok(empty()), "s")
                .unwrap()
                .data
                .is_empty()
        );
    }

    #[test]
    fn empty_on_not_found_maps_only_404() {
        let res = empty_on_not_found(Err(upstream(404)), "s").unwrap();
        assert!(res.data.is_empty());
        assert_eq!(res.source, "s");
        assert!(matches!(
            empty_on_not_found(Err(upstream(403)), "s"),
            Err(AppError::Upstream { .. })
        ));
    }

    #[test]
    fn finish_list_other_upstream_errors_pass_through() {
        assert!(matches!(
            finish_list(2, true, Err(upstream(502)), "s"),
            Err(AppError::Upstream { .. })
        ));
    }

    #[test]
    fn paged_adds_a_zero_based_page_after_the_first() {
        assert_eq!(paged("https://x/best".to_string(), 1), "https://x/best");
        assert_eq!(paged("https://x/best".to_string(), 3), "https://x/best/2");
    }

    #[test]
    fn with_page_adds_a_page_parameter_after_the_first() {
        assert_eq!(with_page("https://x/a/".to_string(), 1), "https://x/a/");
        assert_eq!(
            with_page("https://x/a/".to_string(), 2),
            "https://x/a/?page=2"
        );
        assert_eq!(
            with_page("https://x/?q=k".to_string(), 3),
            "https://x/?q=k&page=3"
        );
    }

    #[test]
    fn top_month_is_the_previous_month() {
        let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(previous_month(date(2026, 12, 10)), "2026-11");
        assert_eq!(previous_month(date(2027, 1, 1)), "2026-12");
    }

    #[test]
    fn path_id_requires_known_kind() {
        let kinds = ["model", "channels"];
        assert!(is_valid_path_id("model/jane-doe", &kinds));
        assert!(!is_valid_path_id("/model/x", &kinds));
        assert!(!is_valid_path_id("pornstar/x", &kinds));
        assert!(!is_valid_path_id("model/../x", &kinds));
        assert!(!is_valid_path_id("model/x?y=1", &kinds));
        assert!(!is_valid_path_id("model", &kinds));
        assert!(!is_valid_path_id("model/", &kinds));
    }

    #[tokio::test]
    async fn fetch_list_caches_parsed_list_and_ends_quietly_past_the_last_page() {
        use crate::cache::CacheService;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0_u8; 512];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(buf.get(..n).unwrap_or_default());
                let response: &[u8] = if request.contains("/gone") {
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"
                } else {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"
                };
                let _ = stream.write_all(response).await;
            }
        });

        let cache = CacheService::new(64 * 1024, 1, None, false).unwrap();
        let fetch = FetchService::new(reqwest::Client::new(), None, cache, "ua".to_string());
        let parses = Arc::new(AtomicUsize::new(0));
        let parse = |body: &[u8]| {
            parses.fetch_add(1, Ordering::Relaxed);
            assert_eq!(body, b"ok");
            Ok(empty())
        };

        let url = format!("http://{addr}/list");
        let first = fetch_list(&fetch, &url, 2, true, parse).await.unwrap();
        assert!(first.data.is_empty());
        let again = fetch_list(&fetch, &url, 2, true, parse).await.unwrap();
        assert!(again.data.is_empty());
        assert_eq!(parses.load(Ordering::Relaxed), 1);
        assert!(
            fetch
                .cached::<SearchResponse>(&format!("v2:list:{url}"))
                .await
                .is_some()
        );
        assert!(matches!(
            fetch_list(&fetch, &url, 1, true, parse).await,
            Err(AppError::Scraper(_))
        ));

        let gone = format!("http://{addr}/gone");
        let past_end = fetch_list(&fetch, &gone, 3, true, parse).await.unwrap();
        assert!(past_end.data.is_empty());
        assert_eq!(past_end.source, gone);
        assert!(fetch_list(&fetch, &gone, 1, true, parse).await.is_err());
    }

    #[test]
    fn video_details_omits_absent_fields() {
        let details = VideoDetails {
            title: "t".to_string(),
            id: "i".to_string(),
            image: None,
            duration: Some("1:00".to_string()),
            views: None,
            rating: None,
            uploaded: None,
            upvoted: None,
            downvoted: None,
            channel: None,
            uploader: None,
            models: Vec::new(),
            tags: Vec::new(),
        };
        let json = serde_json::to_value(&details).unwrap();
        for key in [
            "views",
            "uploader",
            "rating",
            "upvoted",
            "downvoted",
            "channel",
        ] {
            assert!(json.get(key).is_none(), "{key} should be omitted");
        }
        assert_eq!(json["duration"], "1:00");

        let with = VideoDetails {
            uploader: Some(Uploader {
                name: "n".to_string(),
                id: "model/n".to_string(),
            }),
            ..details
        };
        let json = serde_json::to_value(&with).unwrap();
        assert_eq!(json["uploader"]["id"], "model/n");
    }
}
