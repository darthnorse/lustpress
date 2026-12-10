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

pub(crate) fn search_url(key: &str, page: u32) -> String {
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

pub struct Site;

impl WebSite for Site {
    const KINDS: &'static [&'static str] = KINDS;

    fn front_url(page: u32) -> String {
        if page <= 1 {
            format!("{BASE_URL}/")
        } else {
            with_page(format!("{BASE_URL}/video"), page)
        }
    }

    fn newest(page: u32) -> Newest {
        Newest::Fetch(with_page(format!("{BASE_URL}/video?o=cm"), page))
    }

    fn top_url(page: u32) -> String {
        with_page(format!("{BASE_URL}/video?o=tr"), page)
    }

    /// `search/{term}` ids are search-backed categories, `_` standing for a space (terms
    /// with a literal `_` are left out of the categories, so this is reversible).
    fn category_url(id: &str, page: u32) -> String {
        match id.strip_prefix(parse::SEARCH_CATEGORY_PREFIX) {
            Some(term) => search_url(&term.replace('_', " "), page),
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

    fn categories_url() -> String {
        format!("{BASE_URL}/categories")
    }

    fn parse_list(body: &[u8], url: &str, _page: u32) -> Result<SearchResponse, AppError> {
        parse::parse_pornhub_list(body, url)
    }

    fn parse_categories(body: &[u8], url: &str) -> Result<CategoriesResponse, AppError> {
        parse::parse_pornhub_categories(body, url)
    }
}

/// Pornhub answers a search without results with a 404 on the first page too.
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
        assert_eq!(Site::front_url(1), "https://www.pornhub.com/");
        assert_eq!(Site::front_url(2), "https://www.pornhub.com/video?page=2");
        assert_eq!(
            Site::newest(1),
            Newest::Fetch("https://www.pornhub.com/video?o=cm".to_string())
        );
        assert_eq!(
            Site::newest(3),
            Newest::Fetch("https://www.pornhub.com/video?o=cm&page=3".to_string())
        );
        assert_eq!(
            Site::top_url(2),
            "https://www.pornhub.com/video?o=tr&page=2"
        );
        assert_eq!(
            Site::category_url("17", 1),
            "https://www.pornhub.com/video?c=17"
        );
        assert_eq!(
            Site::category_url("17", 2),
            "https://www.pornhub.com/video?c=17&page=2"
        );
        assert_eq!(
            Site::category_url("search/ai", 2),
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
            Site::uploader_url("model/itspoppypalmers", 1),
            "https://www.pornhub.com/model/itspoppypalmers/videos"
        );
        assert_eq!(
            Site::uploader_url("channels/vip-4k", 2),
            "https://www.pornhub.com/channels/vip-4k/videos?page=2"
        );
        assert_eq!(
            Site::uploader_url("users/nastyclub", 2),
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
