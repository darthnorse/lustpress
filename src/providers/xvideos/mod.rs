pub mod parse;

use crate::error::{AppError, SafeQuery};
use crate::model::{CategoriesResponse, SearchResponse, VideoResponse};
use crate::providers::listing::{
    IdPageQuery, PageQuery, finish_list, is_valid_path_id, parse_page,
};
use crate::state::AppState;
use crate::util::{encode_query, is_valid_id};
use axum::{Json, Router, extract::State, routing::get};
use chrono::{Datelike, NaiveDate, Utc};
use serde::Deserialize;

const BASE_URL: &str = "https://www.xvideos.com";
const KINDS: &[&str] = &[parse::ACCOUNT_KIND];

#[derive(Debug, Deserialize)]
pub struct IdQuery {
    pub id: String,
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub key: String,
    pub page: Option<String>,
}

pub fn build_xvideos_url(id: &str) -> String {
    let clean = id.trim_start_matches('/');
    if clean.starts_with("video") {
        format!("{BASE_URL}/{clean}")
    } else {
        format!("{BASE_URL}/video{clean}")
    }
}

fn paged(first: String, page: u32) -> String {
    if page <= 1 {
        first
    } else {
        format!("{first}/{}", page - 1)
    }
}

fn front_url(page: u32) -> String {
    if page <= 1 {
        format!("{BASE_URL}/")
    } else {
        format!("{BASE_URL}/new/{}", page - 1)
    }
}

fn top_url(month: &str, page: u32) -> String {
    paged(format!("{BASE_URL}/best/{month}"), page)
}

fn category_url(id: &str, page: u32) -> String {
    paged(format!("{BASE_URL}/c/{id}"), page)
}

fn uploader_url(id: &str, page: u32) -> String {
    format!("{BASE_URL}/{id}/videos/new/{}", page.saturating_sub(1))
}

fn search_url(key: &str, page: u32) -> String {
    let encoded_key = encode_query(key);
    if page <= 1 {
        format!("{BASE_URL}/?k={encoded_key}")
    } else {
        format!("{BASE_URL}/?k={encoded_key}&p={}", page - 1)
    }
}

fn previous_month(today: NaiveDate) -> String {
    if today.month() == 1 {
        format!("{}-12", today.year() - 1)
    } else {
        format!("{}-{:02}", today.year(), today.month() - 1)
    }
}

async fn fetch_list(
    state: &AppState,
    url: &str,
    page: u32,
    empty_first_page_is_error: bool,
) -> Result<SearchResponse, AppError> {
    let cache_key = format!("v2:list:{url}");
    let result = state
        .fetch
        .fetch_parsed(&cache_key, url, |b| parse::parse_xvideos_list(b, url, page))
        .await;
    finish_list(page, empty_first_page_is_error, result, url)
}

pub async fn fetch_get(state: &AppState, id: &str) -> Result<VideoResponse, AppError> {
    let url = build_xvideos_url(id);
    let cache_key = format!("v2:video:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, parse::parse_xvideos_get)
        .await
}

pub async fn fetch_search(
    state: &AppState,
    key: &str,
    page: u32,
) -> Result<SearchResponse, AppError> {
    fetch_list(state, &search_url(key, page), page, false).await
}

pub async fn fetch_front(state: &AppState, page: u32) -> Result<SearchResponse, AppError> {
    fetch_list(state, &front_url(page), page, true).await
}

pub async fn fetch_top(state: &AppState, page: u32) -> Result<SearchResponse, AppError> {
    let month = previous_month(Utc::now().date_naive());
    fetch_list(state, &top_url(&month, page), page, true).await
}

pub async fn fetch_category(
    state: &AppState,
    id: &str,
    page: u32,
) -> Result<SearchResponse, AppError> {
    fetch_list(state, &category_url(id, page), page, true).await
}

pub async fn fetch_uploader(
    state: &AppState,
    id: &str,
    page: u32,
) -> Result<SearchResponse, AppError> {
    let url = uploader_url(id, page);
    let cache_key = format!("v2:list:{url}");
    let result = state
        .fetch
        .fetch_parsed(&cache_key, &url, |b| parse::parse_xvideos_uploader(b, &url))
        .await;
    finish_list(page, true, result, &url)
}

pub async fn fetch_categories(state: &AppState) -> Result<CategoriesResponse, AppError> {
    let url = format!("{BASE_URL}/");
    let cache_key = format!("v2:cats:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, |b| {
            parse::parse_xvideos_categories(b, &url)
        })
        .await
}

pub async fn fetch_related(state: &AppState, id: &str) -> Result<SearchResponse, AppError> {
    let url = build_xvideos_url(id);
    let cache_key = format!("v2:list:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, |b| parse::parse_xvideos_related(b, &url))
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

pub async fn newest_handler() -> Json<SearchResponse> {
    Json(SearchResponse {
        success: true,
        data: Vec::new(),
        source: format!("{BASE_URL}/new"),
    })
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
    fn list_urls_page_from_zero_after_first() {
        assert_eq!(front_url(1), "https://www.xvideos.com/");
        assert_eq!(front_url(2), "https://www.xvideos.com/new/1");
        assert_eq!(
            top_url("2026-11", 1),
            "https://www.xvideos.com/best/2026-11"
        );
        assert_eq!(
            top_url("2026-11", 3),
            "https://www.xvideos.com/best/2026-11/2"
        );
        assert_eq!(
            category_url("Amateur-65", 1),
            "https://www.xvideos.com/c/Amateur-65"
        );
        assert_eq!(
            category_url("Amateur-65", 2),
            "https://www.xvideos.com/c/Amateur-65/1"
        );
        assert_eq!(
            uploader_url("channels/teamskeet", 1),
            "https://www.xvideos.com/channels/teamskeet/videos/new/0"
        );
        assert_eq!(search_url("a b", 1), "https://www.xvideos.com/?k=a+b");
        assert_eq!(search_url("a b", 2), "https://www.xvideos.com/?k=a+b&p=1");
    }

    #[test]
    fn top_month_is_the_previous_month() {
        let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(previous_month(date(2026, 12, 10)), "2026-11");
        assert_eq!(previous_month(date(2027, 1, 1)), "2026-12");
    }

    #[test]
    fn uploader_ids_need_the_channels_kind() {
        assert!(is_valid_path_id("channels/teamskeet", KINDS));
        assert!(!is_valid_path_id("teamskeet", KINDS));
        assert!(!is_valid_path_id("channels", KINDS));
    }
}
