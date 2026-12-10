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

pub(super) const BASE_URL: &str = "https://www.xnxx.com";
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

pub fn build_xnxx_url(id: &str) -> String {
    let clean = id.trim_start_matches('/');
    if clean.starts_with("video") {
        format!("{BASE_URL}/{clean}")
    } else {
        format!("{BASE_URL}/video-{clean}")
    }
}

fn top_url_for(month: &str, page: u32) -> String {
    paged(format!("{BASE_URL}/best/{month}"), page)
}

pub(crate) fn search_url(key: &str, page: u32) -> String {
    paged(format!("{BASE_URL}/search/{}", encode_query(key)), page)
}

pub async fn fetch_get(state: &AppState, id: &str) -> Result<VideoResponse, AppError> {
    let url = build_xnxx_url(id);
    let cache_key = format!("v2:video:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, parse::parse_xnxx_get)
        .await
}

pub struct Site;

impl WebSite for Site {
    const KINDS: &'static [&'static str] = KINDS;

    fn front_url(page: u32) -> String {
        paged(format!("{BASE_URL}/todays-selection"), page)
    }

    fn newest(_page: u32) -> Newest {
        Newest::Unavailable(format!("{BASE_URL}/"))
    }

    fn top_url(page: u32) -> String {
        top_url_for(&previous_month(Utc::now().date_naive()), page)
    }

    fn category_url(id: &str, page: u32) -> String {
        paged(format!("{BASE_URL}/search/{id}"), page)
    }

    fn uploader_url(id: &str, page: u32) -> String {
        format!("{BASE_URL}/{id}/videos/new/{}", page.saturating_sub(1))
    }

    fn categories_url() -> String {
        format!("{BASE_URL}/")
    }

    fn parse_list(body: &[u8], url: &str, page: u32) -> Result<SearchResponse, AppError> {
        parse::parse_xnxx_list(body, url, page)
    }

    fn parse_uploader(body: &[u8], url: &str, _page: u32) -> Result<SearchResponse, AppError> {
        parse::parse_xnxx_uploader(body, url)
    }

    fn parse_categories(body: &[u8], url: &str) -> Result<CategoriesResponse, AppError> {
        parse::parse_xnxx_categories(body, url)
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
    let url = build_xnxx_url(id);
    let cache_key = format!("v2:list:{url}");
    state
        .fetch
        .fetch_parsed(&cache_key, &url, |b| parse::parse_xnxx_related(b, &url))
        .await
}

pub async fn fetch_random_video(state: &AppState) -> Result<VideoResponse, AppError> {
    let search_res = fetch_site_list::<Site>(
        &state.fetch,
        &format!("{BASE_URL}/search/random/random"),
        1,
        true,
    )
    .await?;
    let random_item = crate::util::pick_random_item(&search_res.data)
        .ok_or_else(|| AppError::Scraper("No videos found on random page".to_string()))?;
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
    Ok(Json(fetch_random_video(&state).await?))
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
    fn test_build_xnxx_url() {
        assert_eq!(
            build_xnxx_url("video-1crugx78/chainsaw_man_hentai"),
            "https://www.xnxx.com/video-1crugx78/chainsaw_man_hentai"
        );
        assert_eq!(
            build_xnxx_url("/video-1crugx78/chainsaw_man_hentai"),
            "https://www.xnxx.com/video-1crugx78/chainsaw_man_hentai"
        );
        assert_eq!(
            build_xnxx_url("1crugx78/chainsaw_man_hentai"),
            "https://www.xnxx.com/video-1crugx78/chainsaw_man_hentai"
        );
    }

    #[test]
    fn list_urls_page_from_zero_after_first() {
        assert_eq!(Site::front_url(1), "https://www.xnxx.com/todays-selection");
        assert_eq!(
            Site::front_url(2),
            "https://www.xnxx.com/todays-selection/1"
        );
        assert_eq!(
            top_url_for("2026-11", 1),
            "https://www.xnxx.com/best/2026-11"
        );
        assert_eq!(
            top_url_for("2026-11", 3),
            "https://www.xnxx.com/best/2026-11/2"
        );
        assert_eq!(
            Site::category_url("milf", 1),
            "https://www.xnxx.com/search/milf"
        );
        assert_eq!(
            Site::category_url("milf", 2),
            "https://www.xnxx.com/search/milf/1"
        );
        assert_eq!(
            Site::uploader_url("porn-maker/scott_stark", 1),
            "https://www.xnxx.com/porn-maker/scott_stark/videos/new/0"
        );
        assert_eq!(search_url("a b", 1), "https://www.xnxx.com/search/a+b");
        assert_eq!(search_url("a b", 2), "https://www.xnxx.com/search/a+b/1");
    }

    #[test]
    fn uploader_ids_need_the_porn_maker_kind() {
        assert!(is_valid_path_id("porn-maker/scott_stark", KINDS));
        assert!(!is_valid_path_id("scott_stark", KINDS));
        assert!(!is_valid_path_id("porn-maker", KINDS));
        assert!(!is_valid_path_id("profiles/darkxsite", KINDS));
    }
}
