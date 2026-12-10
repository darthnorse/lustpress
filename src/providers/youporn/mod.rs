pub mod parse;

use crate::error::{AppError, SafeQuery};
use crate::model::{CategoriesResponse, SearchResponse, VideoResponse};
use crate::providers::listing::{
    IdPageQuery, PageQuery, empty_on_not_found, fetch_list, is_valid_path_id, parse_page, with_page,
};
use crate::state::AppState;
use crate::util::{encode_query, is_valid_id};
use axum::{Json, Router, extract::State, routing::get};
use serde::Deserialize;

pub(super) const BASE_URL: &str = "https://www.youporn.com";
pub(super) const KINDS: &[&str] = &["amateur", "channel", "pornstar"];

#[derive(Debug, Deserialize)]
pub struct IdQuery {
    pub id: String,
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub key: String,
    pub page: Option<String>,
}

pub fn build_youporn_url(id: &str) -> String {
    format!("{BASE_URL}/watch/{}/", id.trim_matches('/'))
}

fn front_url(page: u32) -> String {
    with_page(format!("{BASE_URL}/"), page)
}

fn newest_url(page: u32) -> String {
    with_page(format!("{BASE_URL}/browse/time/"), page)
}

fn top_url(page: u32) -> String {
    with_page(format!("{BASE_URL}/top_rated/"), page)
}

fn category_url(id: &str, page: u32) -> String {
    with_page(format!("{BASE_URL}/category/{id}/"), page)
}

fn uploader_url(id: &str, page: u32) -> String {
    with_page(format!("{BASE_URL}/{id}/"), page)
}

fn search_url(key: &str, page: u32) -> String {
    with_page(
        format!("{BASE_URL}/search/?query={}", encode_query(key)),
        page,
    )
}

pub async fn fetch_get(state: &AppState, id: &str) -> Result<VideoResponse, AppError> {
    let url = build_youporn_url(id);
    let cache_key = format!("v2:video:{url}");
    crate::media::fetch_get_with_remote_hls(
        &state.fetch,
        &cache_key,
        &url,
        BASE_URL,
        parse::parse_youporn_get,
    )
    .await
}

async fn fetch_html_list(
    state: &AppState,
    url: &str,
    page: u32,
    empty_first_page_is_error: bool,
) -> Result<SearchResponse, AppError> {
    fetch_list(&state.fetch, url, page, empty_first_page_is_error, |b| {
        parse::parse_youporn_list(b, url)
    })
    .await
}

/// YouPorn answers a search without results with a 404 on the first page too.
pub async fn fetch_search(
    state: &AppState,
    key: &str,
    page: u32,
) -> Result<SearchResponse, AppError> {
    let url = search_url(key, page);
    empty_on_not_found(fetch_html_list(state, &url, page, false).await, &url)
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
    let url = format!("{BASE_URL}/categories/");
    let cache_key = format!("v2:cats:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, |b| {
            parse::parse_youporn_categories(b, &url)
        })
        .await
}

pub async fn fetch_related(state: &AppState, id: &str) -> Result<SearchResponse, AppError> {
    let url = build_youporn_url(id);
    let cache_key = format!("v2:list:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, |b| parse::parse_youporn_related(b, &url))
        .await
}

pub async fn fetch_random(state: &AppState) -> Result<VideoResponse, AppError> {
    let search_res = fetch_front(state, 1).await?;
    let random_item = crate::util::pick_random_item(&search_res.data)
        .ok_or_else(|| AppError::Scraper("No videos found on homepage".to_string()))?;
    fetch_get(state, &random_item.id).await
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
        assert_eq!(front_url(1), "https://www.youporn.com/");
        assert_eq!(front_url(2), "https://www.youporn.com/?page=2");
        assert_eq!(newest_url(1), "https://www.youporn.com/browse/time/");
        assert_eq!(newest_url(3), "https://www.youporn.com/browse/time/?page=3");
        assert_eq!(top_url(1), "https://www.youporn.com/top_rated/");
        assert_eq!(top_url(2), "https://www.youporn.com/top_rated/?page=2");
        assert_eq!(
            category_url("amateur", 1),
            "https://www.youporn.com/category/amateur/"
        );
        assert_eq!(
            category_url("popular-with-women", 2),
            "https://www.youporn.com/category/popular-with-women/?page=2"
        );
        assert_eq!(
            search_url("a b", 1),
            "https://www.youporn.com/search/?query=a+b"
        );
        assert_eq!(
            search_url("a b", 2),
            "https://www.youporn.com/search/?query=a+b&page=2"
        );
    }

    #[test]
    fn uploader_urls_by_kind() {
        assert_eq!(
            uploader_url("amateur/purepleasurex-ph", 1),
            "https://www.youporn.com/amateur/purepleasurex-ph/"
        );
        assert_eq!(
            uploader_url("channel/futanari", 2),
            "https://www.youporn.com/channel/futanari/?page=2"
        );
        assert_eq!(
            uploader_url("pornstar/oksana-katysheva", 2),
            "https://www.youporn.com/pornstar/oksana-katysheva/?page=2"
        );
    }

    #[test]
    fn uploader_ids_need_a_known_kind() {
        assert!(is_valid_path_id("amateur/purepleasurex-ph", KINDS));
        assert!(is_valid_path_id("channel/futanari", KINDS));
        assert!(is_valid_path_id("pornstar/oksana-katysheva", KINDS));
        assert!(!is_valid_path_id("uservids/someone", KINDS));
        assert!(!is_valid_path_id("channels/futanari", KINDS));
        assert!(!is_valid_path_id("channel", KINDS));
    }

    #[test]
    fn video_url_round_trips_the_id() {
        assert_eq!(
            build_youporn_url("189700021"),
            "https://www.youporn.com/watch/189700021/"
        );
        assert_eq!(
            build_youporn_url("/189700021/"),
            "https://www.youporn.com/watch/189700021/"
        );
    }
}
