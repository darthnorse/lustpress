use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use chrono::{Datelike, NaiveDate};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::LazyLock;

use crate::error::{AppError, SafeQuery};
use crate::fetch::FetchService;
use crate::model::{CategoriesResponse, Category, SearchItem, SearchResponse};
use crate::state::AppState;
use crate::util::{
    absent, capture_group, decode_entities, is_valid_id, select_all, slice_list_window,
    static_regex,
};

static RE_CURRENT_PAGE: LazyLock<Option<Regex>> =
    LazyLock::new(|| static_regex(r#"<a class="(?:active|current)" href=""[^>]*>(\d+)<"#));

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    pub page: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct IdPageQuery {
    pub id: String,
    pub page: Option<String>,
}

/// Where a site's `newest` route reads from.
#[derive(Debug, PartialEq)]
pub enum Newest {
    Fetch(String),
    /// The site has no paged newest listing: the route answers an empty page with this source.
    Unavailable(String),
}

/// A site serving the web listing routes (`front`, `newest`, `top`, `categories`,
/// `category`, `uploader`) through `web_routes`.
pub trait WebSite: 'static {
    /// First segments an uploader id may start with.
    const KINDS: &'static [&'static str];

    fn front_url(page: u32) -> String;
    fn newest(page: u32) -> Newest;
    fn top_url(page: u32) -> String;
    fn category_url(id: &str, page: u32) -> String;
    fn uploader_url(id: &str, page: u32) -> String;
    fn categories_url() -> String;

    fn parse_list(body: &[u8], url: &str, page: u32) -> Result<SearchResponse, AppError>;

    fn parse_uploader(body: &[u8], url: &str, page: u32) -> Result<SearchResponse, AppError> {
        Self::parse_list(body, url, page)
    }

    fn parse_categories(body: &[u8], url: &str) -> Result<CategoriesResponse, AppError>;
}

pub fn web_routes<S: WebSite>() -> Router<AppState> {
    Router::new()
        .route("/front", get(front_handler::<S>))
        .route("/newest", get(newest_handler::<S>))
        .route("/top", get(top_handler::<S>))
        .route("/categories", get(categories_handler::<S>))
        .route("/category", get(category_handler::<S>))
        .route("/uploader", get(uploader_handler::<S>))
}

pub async fn fetch_site_list<S: WebSite>(
    fetch: &FetchService,
    url: &str,
    page: u32,
    empty_first_page_is_error: bool,
) -> Result<SearchResponse, AppError> {
    fetch_list(fetch, url, page, empty_first_page_is_error, |b| {
        S::parse_list(b, url, page)
    })
    .await
}

pub async fn fetch_categories(
    fetch: &FetchService,
    url: &str,
    parse: fn(&[u8], &str) -> Result<CategoriesResponse, AppError>,
) -> Result<CategoriesResponse, AppError> {
    let cache_key = format!("v2:cats:{url}");
    fetch.fetch_parsed(&cache_key, url, |b| parse(b, url)).await
}

async fn front_handler<S: WebSite>(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<PageQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    let page = parse_page(query.page.as_deref());
    let url = S::front_url(page);
    Ok(Json(
        fetch_site_list::<S>(&state.fetch, &url, page, true).await?,
    ))
}

async fn newest_handler<S: WebSite>(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<PageQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    let page = parse_page(query.page.as_deref());
    let res = match S::newest(page) {
        Newest::Fetch(url) => fetch_site_list::<S>(&state.fetch, &url, page, true).await?,
        Newest::Unavailable(source) => SearchResponse {
            success: true,
            data: Vec::new(),
            source,
        },
    };
    Ok(Json(res))
}

async fn top_handler<S: WebSite>(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<PageQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    let page = parse_page(query.page.as_deref());
    let url = S::top_url(page);
    Ok(Json(
        fetch_site_list::<S>(&state.fetch, &url, page, true).await?,
    ))
}

async fn categories_handler<S: WebSite>(
    State(state): State<AppState>,
) -> Result<Json<CategoriesResponse>, AppError> {
    let url = S::categories_url();
    Ok(Json(
        fetch_categories(&state.fetch, &url, S::parse_categories).await?,
    ))
}

async fn category_handler<S: WebSite>(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<IdPageQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    if !is_valid_id(&query.id) {
        return Err(AppError::Validation(
            "Invalid category ID format".to_string(),
        ));
    }
    let page = parse_page(query.page.as_deref());
    let url = S::category_url(&query.id, page);
    Ok(Json(
        fetch_site_list::<S>(&state.fetch, &url, page, true).await?,
    ))
}

async fn uploader_handler<S: WebSite>(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<IdPageQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    if !is_valid_path_id(&query.id, S::KINDS) {
        return Err(AppError::Validation(
            "Invalid uploader ID format".to_string(),
        ));
    }
    let page = parse_page(query.page.as_deref());
    let url = S::uploader_url(&query.id, page);
    let res = fetch_list(&state.fetch, &url, page, true, |b| {
        S::parse_uploader(b, &url, page)
    })
    .await?;
    Ok(Json(res))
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

fn empty_list(source: &str) -> SearchResponse {
    SearchResponse {
        success: true,
        data: Vec::new(),
        source: source.to_string(),
    }
}

/// Ends the list quietly when a site answers a page past the last with a 404.
pub fn finish_list(
    page: u32,
    result: Result<SearchResponse, AppError>,
    source: &str,
) -> Result<SearchResponse, AppError> {
    match result {
        Err(AppError::Upstream { status, .. }) if page > 1 && status == StatusCode::NOT_FOUND => {
            Ok(empty_list(source))
        }
        other => other,
    }
}

/// Runs inside the parse step so an empty first page is an error that never reaches the cache.
pub fn reject_empty_first_page(
    page: u32,
    empty_first_page_is_error: bool,
    res: SearchResponse,
) -> Result<SearchResponse, AppError> {
    if page == 1 && empty_first_page_is_error && res.data.is_empty() {
        return Err(AppError::Scraper("No result found".to_string()));
    }
    Ok(res)
}

/// For sites that answer a search without results with a 404 on the first page too.
pub fn empty_on_not_found(
    result: Result<SearchResponse, AppError>,
    source: &str,
) -> Result<SearchResponse, AppError> {
    match result {
        Err(AppError::Upstream { status, .. }) if status == StatusCode::NOT_FOUND => {
            Ok(empty_list(source))
        }
        other => other,
    }
}

/// Fetches and parses one list page, caching only pages with videos: an empty page may be a
/// transient upstream glitch (consent wall, outage) that must not stick for the cache TTL.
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
    let result = fetch
        .fetch_parsed_if(
            &cache_key,
            url,
            |b| reject_empty_first_page(page, empty_first_page_is_error, parse(b)?),
            |res| !res.data.is_empty(),
        )
        .await;
    finish_list(page, result, url)
}

fn shown_page(html: &str) -> Option<u32> {
    capture_group(&RE_CURRENT_PAGE, html, 1).and_then(|n| n.parse().ok())
}

/// Parses an Xvideos or XNXX listing. Both answer a page past the last with the last page,
/// so a page whose pagination marks an earlier page as current is empty.
pub fn parse_paged_list(
    body: &[u8],
    url: &str,
    page: u32,
    slice: fn(&str) -> &str,
    extract: fn(&Html) -> Vec<SearchItem>,
) -> Result<SearchResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);
    if shown_page(&html_str).is_some_and(|shown| shown < page) {
        return Ok(empty_list(url));
    }
    let sliced = slice(&html_str);
    let mut data = {
        let document = Html::parse_document(sliced);
        extract(&document)
    };
    if data.is_empty() && sliced.len() < html_str.len() {
        let full_doc = Html::parse_document(&html_str);
        data = extract(&full_doc);
    }
    Ok(SearchResponse {
        success: true,
        data,
        source: url.to_string(),
    })
}

/// The account-videos JSON Xvideos and XNXX serve for uploader listings.
#[derive(Debug, Deserialize)]
struct AccountVideos {
    #[serde(default)]
    result: bool,
    #[serde(default)]
    code: i64,
    #[serde(default)]
    videos: Vec<AccountVideo>,
}

#[derive(Debug, Deserialize)]
struct AccountVideo {
    #[serde(default)]
    eid: String,
    #[serde(default)]
    u: String,
    #[serde(default)]
    i: String,
    #[serde(default)]
    tf: String,
    #[serde(default)]
    t: String,
    #[serde(default)]
    d: String,
    #[serde(default)]
    n: String,
    #[serde(default)]
    r: String,
}

const ACCOUNT_PAST_LAST_PAGE: i64 = 404;

/// Maps account-videos JSON to a list page. `video_id` builds an id from the embed id and the
/// slug, `link` the watch URL of an id; embeds are `{base_url}/embedframe/{eid}`.
pub fn parse_account_videos(
    body: &[u8],
    url: &str,
    base_url: &str,
    video_id: impl Fn(&str, &str) -> Option<String>,
    link: impl Fn(&str) -> String,
) -> Result<SearchResponse, AppError> {
    let listing: AccountVideos = serde_json::from_slice(body)
        .map_err(|e| AppError::Scraper(format!("Failed to parse uploader videos JSON: {e}")))?;
    if !listing.result {
        if listing.code == ACCOUNT_PAST_LAST_PAGE {
            return Ok(empty_list(url));
        }
        return Err(AppError::Scraper(format!(
            "Uploader videos request failed (code {})",
            listing.code
        )));
    }

    let data = listing
        .videos
        .into_iter()
        .filter_map(|video| {
            let slug = video.u.rsplit('/').next()?;
            let id = video_id(&video.eid, slug)?;
            Some(SearchItem {
                link: link(&id),
                title: absent(&decode_entities(&video.tf)).or_else(|| absent(&video.t)),
                image: absent(&video.i),
                duration: absent(&video.d),
                rating: absent(&video.r),
                views: absent(&video.n),
                uploader: None,
                video: Some(format!("{base_url}/embedframe/{}", video.eid)),
                id,
            })
        })
        .collect();

    Ok(SearchResponse {
        success: true,
        data,
        source: url.to_string(),
    })
}

pub fn categories_response(data: Vec<Category>, url: &str) -> Result<CategoriesResponse, AppError> {
    if data.is_empty() {
        return Err(AppError::Scraper("No categories found".to_string()));
    }
    Ok(CategoriesResponse {
        success: true,
        data,
        source: url.to_string(),
    })
}

/// Categories from an HTML page: the `starts`..`ends` window, one `item` per category,
/// first occurrence of each id in site order.
pub fn parse_html_categories(
    body: &[u8],
    url: &str,
    starts: &[&str],
    ends: &[&str],
    item: &Option<Selector>,
    extract: impl Fn(ElementRef<'_>) -> Option<Category>,
) -> Result<CategoriesResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);
    let sliced = slice_list_window(&html_str, starts, ends);
    let mut seen = HashSet::new();
    let data: Vec<Category> = {
        let document = Html::parse_document(sliced);
        select_all(&document, item)
            .filter_map(&extract)
            .filter(|c| seen.insert(c.id.clone()))
            .collect()
    };
    categories_response(data, url)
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
    fn listing_static_regexes_compile() {
        assert!(RE_CURRENT_PAGE.is_some());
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
        let res = finish_list(2, Err(upstream(404)), "s").unwrap();
        assert!(res.data.is_empty());
        assert!(res.success);
        assert_eq!(res.source, "s");
    }

    #[test]
    fn finish_list_first_page_404_is_error() {
        assert!(finish_list(1, Err(upstream(404)), "s").is_err());
    }

    #[test]
    fn reject_empty_first_page_only_on_page_one() {
        assert!(matches!(
            reject_empty_first_page(1, true, empty()),
            Err(AppError::Scraper(_))
        ));
        assert!(
            reject_empty_first_page(1, false, empty())
                .unwrap()
                .data
                .is_empty()
        );
        assert!(
            reject_empty_first_page(2, true, empty())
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
            finish_list(2, Err(upstream(502)), "s"),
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

    fn item(id: &str) -> SearchItem {
        SearchItem {
            title: None,
            id: id.to_string(),
            image: None,
            duration: None,
            rating: None,
            views: None,
            uploader: None,
            video: None,
            link: format!("https://x/{id}"),
        }
    }

    #[tokio::test]
    async fn fetch_list_caches_only_pages_with_videos_and_ends_quietly_past_the_last_page() {
        use crate::cache::CacheService;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let server_hits = Arc::clone(&hits);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                server_hits.fetch_add(1, Ordering::Relaxed);
                let mut buf = [0_u8; 512];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(buf.get(..n).unwrap_or_default());
                let response: &[u8] = if request.contains("/gone") {
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"
                } else if request.contains("/full") {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nfull"
                } else {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"
                };
                let _ = stream.write_all(response).await;
            }
        });

        let cache = CacheService::new(64 * 1024, 1, None, false).unwrap();
        let fetch = FetchService::new(reqwest::Client::new(), None, cache, "ua".to_string());
        let parse = |body: &[u8]| {
            let mut res = empty();
            if body == b"full" {
                res.data.push(item("a"));
            }
            Ok(res)
        };

        let full = format!("http://{addr}/full");
        assert_eq!(
            fetch_list(&fetch, &full, 1, true, parse)
                .await
                .unwrap()
                .data
                .len(),
            1
        );
        assert_eq!(
            fetch_list(&fetch, &full, 1, true, parse)
                .await
                .unwrap()
                .data
                .len(),
            1
        );
        assert_eq!(hits.load(Ordering::Relaxed), 1);

        let url = format!("http://{addr}/list");
        for _ in 0..2 {
            assert!(matches!(
                fetch_list(&fetch, &url, 1, true, parse).await,
                Err(AppError::Scraper(_))
            ));
        }
        assert_eq!(
            hits.load(Ordering::Relaxed),
            3,
            "an empty first page is fetched again"
        );
        assert!(
            fetch
                .cached::<SearchResponse>(&format!("v2:list:{url}"))
                .await
                .is_none()
        );

        let page2 = format!("http://{addr}/list/2");
        for _ in 0..2 {
            assert!(
                fetch_list(&fetch, &page2, 2, true, parse)
                    .await
                    .unwrap()
                    .data
                    .is_empty()
            );
        }
        assert_eq!(
            hits.load(Ordering::Relaxed),
            5,
            "an empty later page is fetched again"
        );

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
