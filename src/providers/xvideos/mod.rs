pub mod parse;

use crate::error::{AppError, SafeQuery};
use crate::model::{CategoriesResponse, SearchResponse, VideoResponse};
use crate::providers::listing::{
    Newest, WebSite, fetch_site_list, paged, parse_page, previous_month, web_routes,
};
use crate::state::AppState;
use crate::util::{encode_query, is_valid_id};
use axum::{Json, Router, extract::State, routing::get};
use chrono::Utc;
use serde::Deserialize;

pub(super) const BASE_URL: &str = "https://www.xvideos.com";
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

fn top_url_for(month: &str, page: u32) -> String {
    paged(format!("{BASE_URL}/best/{month}"), page)
}

pub(crate) fn search_url(key: &str, page: u32) -> String {
    let encoded_key = encode_query(key);
    if page <= 1 {
        format!("{BASE_URL}/?k={encoded_key}")
    } else {
        format!("{BASE_URL}/?k={encoded_key}&p={}", page - 1)
    }
}

pub async fn fetch_get(state: &AppState, id: &str) -> Result<VideoResponse, AppError> {
    let url = build_xvideos_url(id);
    let cache_key = format!("v2:video:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, parse::parse_xvideos_get)
        .await
}

pub struct Site;

impl WebSite for Site {
    const KINDS: &'static [&'static str] = KINDS;

    fn front_url(page: u32) -> String {
        if page <= 1 {
            format!("{BASE_URL}/")
        } else {
            format!("{BASE_URL}/new/{}", page - 1)
        }
    }

    fn newest(_page: u32) -> Newest {
        Newest::Unavailable(format!("{BASE_URL}/new"))
    }

    fn top_url(page: u32) -> String {
        top_url_for(&previous_month(Utc::now().date_naive()), page)
    }

    fn category_url(id: &str, page: u32) -> String {
        paged(format!("{BASE_URL}/c/{id}"), page)
    }

    fn uploader_url(id: &str, page: u32) -> String {
        format!("{BASE_URL}/{id}/videos/new/{}", page.saturating_sub(1))
    }

    fn categories_url() -> String {
        format!("{BASE_URL}/")
    }

    fn parse_list(body: &[u8], url: &str, page: u32) -> Result<SearchResponse, AppError> {
        parse::parse_xvideos_list(body, url, page)
    }

    fn parse_uploader(body: &[u8], url: &str, _page: u32) -> Result<SearchResponse, AppError> {
        parse::parse_xvideos_uploader(body, url)
    }

    fn parse_categories(body: &[u8], url: &str) -> Result<CategoriesResponse, AppError> {
        parse::parse_xvideos_categories(body, url)
    }
}

pub async fn fetch_search(
    state: &AppState,
    key: &str,
    page: u32,
) -> Result<SearchResponse, AppError> {
    fetch_site_list::<Site>(&state.fetch, &search_url(key, page), page, false).await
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
    let search_res = fetch_site_list::<Site>(&state.fetch, &Site::front_url(1), 1, true).await?;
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
        .merge(web_routes::<Site>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::listing::is_valid_path_id;

    #[test]
    fn list_urls_page_from_zero_after_first() {
        assert_eq!(Site::front_url(1), "https://www.xvideos.com/");
        assert_eq!(Site::front_url(2), "https://www.xvideos.com/new/1");
        assert_eq!(
            top_url_for("2026-11", 1),
            "https://www.xvideos.com/best/2026-11"
        );
        assert_eq!(
            top_url_for("2026-11", 3),
            "https://www.xvideos.com/best/2026-11/2"
        );
        assert_eq!(
            Site::category_url("Amateur-65", 1),
            "https://www.xvideos.com/c/Amateur-65"
        );
        assert_eq!(
            Site::category_url("Amateur-65", 2),
            "https://www.xvideos.com/c/Amateur-65/1"
        );
        assert_eq!(
            Site::uploader_url("channels/teamskeet", 1),
            "https://www.xvideos.com/channels/teamskeet/videos/new/0"
        );
        assert_eq!(search_url("a b", 1), "https://www.xvideos.com/?k=a+b");
        assert_eq!(search_url("a b", 2), "https://www.xvideos.com/?k=a+b&p=1");
    }

    #[test]
    fn uploader_ids_need_the_channels_kind() {
        assert!(is_valid_path_id("channels/teamskeet", KINDS));
        assert!(!is_valid_path_id("teamskeet", KINDS));
        assert!(!is_valid_path_id("channels", KINDS));
    }
}
