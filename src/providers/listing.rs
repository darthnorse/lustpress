use axum::http::StatusCode;
use serde::Deserialize;

use crate::error::AppError;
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

pub fn is_valid_path_id(id: &str, kinds: &[&str]) -> bool {
    if !is_valid_id(id) || id.starts_with('/') {
        return false;
    }
    let mut segments = id.split('/');
    segments.next().is_some_and(|kind| kinds.contains(&kind))
        && segments.next().is_some_and(|slug| !slug.is_empty())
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
    fn finish_list_other_upstream_errors_pass_through() {
        assert!(matches!(
            finish_list(2, true, Err(upstream(502)), "s"),
            Err(AppError::Upstream { .. })
        ));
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
