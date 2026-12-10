pub mod parse;

use crate::error::{AppError, SafeQuery};
use crate::model::{CategoriesResponse, SearchResponse, VideoResponse};
use crate::providers::listing::{IdPageQuery, PageQuery, fetch_list, is_valid_path_id, parse_page};
use crate::state::AppState;
use crate::util::{encode_query, is_valid_id};
use axum::http::StatusCode;
use axum::{Json, Router, extract::State, routing::get};
use serde::Deserialize;

pub(super) const BASE_URL: &str = "https://www.pornhub.com";
pub(super) const KINDS: &[&str] = &["model", "channels", "users"];

#[derive(Debug, Deserialize)]
pub struct IdQuery {
    pub id: String,
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub key: String,
    pub page: Option<String>,
}

pub fn build_pornhub_url(id: &str) -> String {
    format!("{BASE_URL}/view_video.php?viewkey={id}")
}

fn with_page(url: String, page: u32) -> String {
    if page <= 1 {
        url
    } else if url.contains('?') {
        format!("{url}&page={page}")
    } else {
        format!("{url}?page={page}")
    }
}

fn front_url(page: u32) -> String {
    if page <= 1 {
        format!("{BASE_URL}/")
    } else {
        with_page(format!("{BASE_URL}/video"), page)
    }
}

fn newest_url(page: u32) -> String {
    with_page(format!("{BASE_URL}/video?o=cm"), page)
}

fn top_url(page: u32) -> String {
    with_page(format!("{BASE_URL}/video?o=tr"), page)
}

fn category_url(id: &str, page: u32) -> String {
    match id.strip_prefix(parse::SEARCH_CATEGORY_PREFIX) {
        Some(term) => search_url(term, page),
        None => with_page(format!("{BASE_URL}/video?c={id}"), page),
    }
}

fn uploader_url(id: &str, page: u32) -> String {
    let videos = if id.starts_with("users/") {
        "videos/public"
    } else {
        "videos"
    };
    with_page(format!("{BASE_URL}/{id}/{videos}"), page)
}

fn search_url(key: &str, page: u32) -> String {
    with_page(
        format!("{BASE_URL}/video/search?search={}", encode_query(key)),
        page,
    )
}

pub async fn fetch_get(state: &AppState, id: &str) -> Result<VideoResponse, AppError> {
    let url = build_pornhub_url(id);
    let cache_key = format!("v2:video:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, |b| {
            let mut res = parse::parse_pornhub_get(b)?;
            res.assets.extend(crate::media::page_hls(b));
            Ok(res)
        })
        .await
}

async fn fetch_html_list(
    state: &AppState,
    url: &str,
    page: u32,
    empty_first_page_is_error: bool,
) -> Result<SearchResponse, AppError> {
    fetch_list(&state.fetch, url, page, empty_first_page_is_error, |b| {
        parse::parse_pornhub_list(b, url)
    })
    .await
}

/// Pornhub answers a search without results with a 404 on the first page too.
pub async fn fetch_search(
    state: &AppState,
    key: &str,
    page: u32,
) -> Result<SearchResponse, AppError> {
    let url = search_url(key, page);
    match fetch_html_list(state, &url, page, false).await {
        Err(AppError::Upstream { status, .. }) if status == StatusCode::NOT_FOUND => {
            Ok(SearchResponse {
                success: true,
                data: Vec::new(),
                source: url,
            })
        }
        other => other,
    }
}

pub async fn fetch_front(state: &AppState, page: u32) -> Result<SearchResponse, AppError> {
    fetch_html_list(state, &front_url(page), page, true).await
}

pub async fn fetch_newest(state: &AppState, page: u32) -> Result<SearchResponse, AppError> {
    fetch_html_list(state, &newest_url(page), page, true).await
}

pub async fn fetch_top(state: &AppState, page: u32) -> Result<SearchResponse, AppError> {
    fetch_html_list(state, &top_url(page), page, true).await
}

pub async fn fetch_category(
    state: &AppState,
    id: &str,
    page: u32,
) -> Result<SearchResponse, AppError> {
    fetch_html_list(state, &category_url(id, page), page, true).await
}

pub async fn fetch_uploader(
    state: &AppState,
    id: &str,
    page: u32,
) -> Result<SearchResponse, AppError> {
    fetch_html_list(state, &uploader_url(id, page), page, true).await
}

pub async fn fetch_categories(state: &AppState) -> Result<CategoriesResponse, AppError> {
    let url = format!("{BASE_URL}/categories");
    let cache_key = format!("v2:cats:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, |b| {
            parse::parse_pornhub_categories(b, &url)
        })
        .await
}

pub async fn fetch_related(state: &AppState, id: &str) -> Result<SearchResponse, AppError> {
    let url = build_pornhub_url(id);
    let cache_key = format!("v2:list:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, |b| parse::parse_pornhub_related(b, &url))
        .await
}

pub async fn fetch_random(state: &AppState) -> Result<VideoResponse, AppError> {
    let url = format!("{BASE_URL}/video/random");
    let cache_key = format!("v2:video:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, parse::parse_pornhub_get)
        .await
}

pub async fn get_handler(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<IdQuery>,
) -> Result<Json<VideoResponse>, AppError> {
    if !is_valid_id(&query.id) {
        return Err(AppError::Validation("Invalid video ID format".to_string()));
    }
    Ok(Json(fetch_get(&state, &query.id).await?))
}

pub async fn search_handler(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<SearchQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    if query.key.is_empty() {
        return Err(AppError::Validation(
            "Parameter key is required".to_string(),
        ));
    }
    let page = parse_page(query.page.as_deref());
    Ok(Json(fetch_search(&state, &query.key, page).await?))
}

pub async fn front_handler(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<PageQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    let page = parse_page(query.page.as_deref());
    Ok(Json(fetch_front(&state, page).await?))
}

pub async fn newest_handler(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<PageQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    let page = parse_page(query.page.as_deref());
    Ok(Json(fetch_newest(&state, page).await?))
}

pub async fn top_handler(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<PageQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    let page = parse_page(query.page.as_deref());
    Ok(Json(fetch_top(&state, page).await?))
}

pub async fn categories_handler(
    State(state): State<AppState>,
) -> Result<Json<CategoriesResponse>, AppError> {
    Ok(Json(fetch_categories(&state).await?))
}

pub async fn category_handler(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<IdPageQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    if !is_valid_id(&query.id) {
        return Err(AppError::Validation(
            "Invalid category ID format".to_string(),
        ));
    }
    let page = parse_page(query.page.as_deref());
    Ok(Json(fetch_category(&state, &query.id, page).await?))
}

pub async fn uploader_handler(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<IdPageQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    if !is_valid_path_id(&query.id, KINDS) {
        return Err(AppError::Validation(
            "Invalid uploader ID format".to_string(),
        ));
    }
    let page = parse_page(query.page.as_deref());
    Ok(Json(fetch_uploader(&state, &query.id, page).await?))
}

pub async fn related_handler(
    State(state): State<AppState>,
    SafeQuery(query): SafeQuery<IdQuery>,
) -> Result<Json<SearchResponse>, AppError> {
    if !is_valid_id(&query.id) {
        return Err(AppError::Validation("Invalid video ID format".to_string()));
    }
    Ok(Json(fetch_related(&state, &query.id).await?))
}

pub async fn random_handler(
    State(state): State<AppState>,
) -> Result<Json<VideoResponse>, AppError> {
    Ok(Json(fetch_random(&state).await?))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/get", get(get_handler))
        .route("/search", get(search_handler))
        .route("/related", get(related_handler))
        .route("/random", get(random_handler))
        .route("/front", get(front_handler))
        .route("/newest", get(newest_handler))
        .route("/top", get(top_handler))
        .route("/categories", get(categories_handler))
        .route("/category", get(category_handler))
        .route("/uploader", get(uploader_handler))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_urls_add_a_page_parameter_after_the_first() {
        assert_eq!(front_url(1), "https://www.pornhub.com/");
        assert_eq!(front_url(2), "https://www.pornhub.com/video?page=2");
        assert_eq!(newest_url(1), "https://www.pornhub.com/video?o=cm");
        assert_eq!(newest_url(3), "https://www.pornhub.com/video?o=cm&page=3");
        assert_eq!(top_url(2), "https://www.pornhub.com/video?o=tr&page=2");
        assert_eq!(category_url("17", 1), "https://www.pornhub.com/video?c=17");
        assert_eq!(
            category_url("17", 2),
            "https://www.pornhub.com/video?c=17&page=2"
        );
        assert_eq!(
            category_url("search/ai", 2),
            "https://www.pornhub.com/video/search?search=ai&page=2"
        );
        assert_eq!(
            search_url("a b", 1),
            "https://www.pornhub.com/video/search?search=a+b"
        );
        assert_eq!(
            search_url("a b", 2),
            "https://www.pornhub.com/video/search?search=a+b&page=2"
        );
    }

    #[test]
    fn uploader_urls_by_kind() {
        assert_eq!(
            uploader_url("model/itspoppypalmers", 1),
            "https://www.pornhub.com/model/itspoppypalmers/videos"
        );
        assert_eq!(
            uploader_url("channels/vip-4k", 2),
            "https://www.pornhub.com/channels/vip-4k/videos?page=2"
        );
        assert_eq!(
            uploader_url("users/nastyclub", 2),
            "https://www.pornhub.com/users/nastyclub/videos/public?page=2"
        );
    }

    #[test]
    fn uploader_ids_need_a_known_kind() {
        assert!(is_valid_path_id("model/itspoppypalmers", KINDS));
        assert!(is_valid_path_id("channels/vip-4k", KINDS));
        assert!(is_valid_path_id("users/nastyclub", KINDS));
        assert!(!is_valid_path_id("pornstar/teddy-tarantino", KINDS));
        assert!(!is_valid_path_id("model", KINDS));
    }

    #[test]
    fn video_url_round_trips_the_viewkey() {
        assert_eq!(
            build_pornhub_url("6afa6ad883ef7"),
            "https://www.pornhub.com/view_video.php?viewkey=6afa6ad883ef7"
        );
    }
}
