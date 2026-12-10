pub mod parse;

use crate::error::{AppError, SafeQuery};
use crate::model::{CategoriesResponse, SearchResponse, VideoResponse};
use crate::providers::listing::{
    Newest, WebSite, empty_on_not_found, fetch_site_list, parse_page, web_routes, with_page,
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

pub(crate) fn search_url(key: &str, page: u32) -> String {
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

pub struct Site;

impl WebSite for Site {
    const KINDS: &'static [&'static str] = KINDS;

    fn front_url(page: u32) -> String {
        with_page(format!("{BASE_URL}/"), page)
    }

    fn newest(page: u32) -> Newest {
        Newest::Fetch(with_page(format!("{BASE_URL}/browse/time/"), page))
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

    fn categories_url() -> String {
        format!("{BASE_URL}/categories/")
    }

    fn parse_list(body: &[u8], url: &str, _page: u32) -> Result<SearchResponse, AppError> {
        parse::parse_youporn_list(body, url)
    }

    fn parse_categories(body: &[u8], url: &str) -> Result<CategoriesResponse, AppError> {
        parse::parse_youporn_categories(body, url)
    }
}

/// YouPorn answers a search without results with a 404 on the first page too.
pub async fn fetch_search(
    state: &AppState,
    key: &str,
    page: u32,
) -> Result<SearchResponse, AppError> {
    let url = search_url(key, page);
    empty_on_not_found(
        fetch_site_list::<Site>(&state.fetch, &url, page, false).await,
        &url,
    )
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
    fn list_urls_add_a_page_parameter_after_the_first() {
        assert_eq!(Site::front_url(1), "https://www.youporn.com/");
        assert_eq!(Site::front_url(2), "https://www.youporn.com/?page=2");
        assert_eq!(
            Site::newest(1),
            Newest::Fetch("https://www.youporn.com/browse/time/".to_string())
        );
        assert_eq!(
            Site::newest(3),
            Newest::Fetch("https://www.youporn.com/browse/time/?page=3".to_string())
        );
        assert_eq!(Site::top_url(1), "https://www.youporn.com/top_rated/");
        assert_eq!(
            Site::top_url(2),
            "https://www.youporn.com/top_rated/?page=2"
        );
        assert_eq!(
            Site::category_url("amateur", 1),
            "https://www.youporn.com/category/amateur/"
        );
        assert_eq!(
            Site::category_url("popular-with-women", 2),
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
            Site::uploader_url("amateur/purepleasurex-ph", 1),
            "https://www.youporn.com/amateur/purepleasurex-ph/"
        );
        assert_eq!(
            Site::uploader_url("channel/futanari", 2),
            "https://www.youporn.com/channel/futanari/?page=2"
        );
        assert_eq!(
            Site::uploader_url("pornstar/oksana-katysheva", 2),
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
