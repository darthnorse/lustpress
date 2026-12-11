//! HLS stream links from the `mediaDefinitions` player config that Pornhub, RedTube and
//! YouPorn embed in their video pages.

use crate::error::AppError;
use crate::fetch::FetchService;
use crate::model::VideoResponse;
use serde::Deserialize;
use serde_json::Value;

const MARKER: &str = "\"mediaDefinitions\":";

#[derive(Debug, Deserialize)]
struct MediaDefinition {
    #[serde(default)]
    format: String,
    #[serde(rename = "videoUrl", default)]
    video_url: String,
    #[serde(default)]
    quality: Value,
    #[serde(default)]
    remote: bool,
}

impl MediaDefinition {
    fn is_hls(&self) -> bool {
        self.format == "hls" && !self.video_url.is_empty()
    }

    fn height(&self) -> u32 {
        match &self.quality {
            Value::String(s) => s.parse().unwrap_or(0),
            Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
            _ => 0,
        }
    }
}

fn parse_definitions(json: &str) -> Vec<MediaDefinition> {
    serde_json::Deserializer::from_str(json)
        .into_iter::<Vec<MediaDefinition>>()
        .next()
        .and_then(Result::ok)
        .unwrap_or_default()
}

fn page_definitions(body: &[u8]) -> Vec<MediaDefinition> {
    let html = String::from_utf8_lossy(body);
    html.split_once(MARKER)
        .map(|(_, rest)| parse_definitions(rest))
        .unwrap_or_default()
}

fn direct_hls(definitions: Vec<MediaDefinition>) -> Vec<String> {
    let mut hls: Vec<MediaDefinition> = definitions
        .into_iter()
        .filter(|d| d.is_hls() && !d.remote)
        .collect();
    hls.sort_by_key(|d| std::cmp::Reverse(d.height()));
    hls.into_iter().map(|d| d.video_url).collect()
}

/// HLS playlists listed directly on the video page (Pornhub), best quality first.
pub fn page_hls(body: &[u8]) -> Vec<String> {
    direct_hls(page_definitions(body))
}

/// The site's own endpoint that answers with the HLS playlists (RedTube, YouPorn),
/// made absolute against `origin`.
pub fn remote_hls_endpoint(body: &[u8], origin: &str) -> Option<String> {
    let url = page_definitions(body)
        .into_iter()
        .find(|d| d.is_hls() && d.remote)?
        .video_url;
    if url.starts_with("http") {
        Some(url)
    } else {
        Some(format!("{}{url}", origin.trim_end_matches('/')))
    }
}

/// HLS playlists from a remote endpoint's JSON answer, best quality first.
pub fn remote_hls(body: &[u8]) -> Vec<String> {
    direct_hls(parse_definitions(&String::from_utf8_lossy(body)))
}

/// Fetches and parses a video page, then appends the HLS playlists its remote media
/// endpoint returns. The page alone only holds a short-lived endpoint URL, so the
/// resolved response is what gets cached. One whose endpoint failed or answered without
/// playlists is returned uncached: even a 403 or 404 may only mean that endpoint URL
/// expired, and the next page fetch brings a fresh one.
pub async fn fetch_get_with_remote_hls(
    fetch: &FetchService,
    cache_key: &str,
    url: &str,
    origin: &str,
    parse: fn(&[u8]) -> Result<VideoResponse, AppError>,
) -> Result<VideoResponse, AppError> {
    if let Some(hit) = fetch.cached::<VideoResponse>(cache_key).await {
        return Ok(hit);
    }
    let body = fetch.fetch_raw_uncached(url).await?;
    let mut res = parse(&body)?;
    if let Some(endpoint) = remote_hls_endpoint(&body, origin) {
        let Ok(media) = fetch.fetch_raw_uncached(&endpoint).await else {
            return Ok(res);
        };
        let playlists = remote_hls(&media);
        if playlists.is_empty() {
            return Ok(res);
        }
        res.assets.extend(playlists);
    }
    fetch.store(cache_key, &res).await;
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORNHUB_PAGE: &str = r#"<script>var flashvars_1 = {"isVR":0,"mediaDefinitions":[{"group":1,"height":480,"format":"hls","videoUrl":"https:\/\/ev-h.phncdn.com\/hls\/480P_2000K_1.mp4\/master.m3u8?validto=2","quality":"480","segmentFormats":{"audio":"ts_aac"}},{"group":1,"height":1080,"format":"hls","videoUrl":"https:\/\/ev-h.phncdn.com\/hls\/1080P_4000K_1.mp4\/master.m3u8?validto=2","quality":"1080"},{"format":"mp4","videoUrl":"https:\/\/www.pornhub.com\/video\/get_media?s=x","quality":[],"remote":true}],"nextVideo":{}};</script>"#;

    const REDTUBE_PAGE: &str = r#"<script>page_params.video_player_setup = {"mediaDefinitions":[{"format":"hls","videoUrl":"\/media\/hls?s=abc","remote":true},{"format":"mp4","videoUrl":"\/media\/mp4?s=abc","remote":true}]};</script>"#;

    const REMOTE_ANSWER: &str = r#"[{"defaultQuality":false,"format":"hls","videoUrl":"https:\/\/cdn\/480P\/master.m3u8","quality":"480"},{"defaultQuality":true,"format":"hls","videoUrl":"https:\/\/cdn\/720P\/master.m3u8","quality":"720"}]"#;

    #[test]
    fn page_hls_sorts_by_quality_and_skips_remote() {
        assert_eq!(
            page_hls(PORNHUB_PAGE.as_bytes()),
            vec![
                "https://ev-h.phncdn.com/hls/1080P_4000K_1.mp4/master.m3u8?validto=2",
                "https://ev-h.phncdn.com/hls/480P_2000K_1.mp4/master.m3u8?validto=2",
            ]
        );
    }

    #[test]
    fn remote_endpoint_is_made_absolute() {
        assert_eq!(
            remote_hls_endpoint(REDTUBE_PAGE.as_bytes(), "https://www.redtube.com/").as_deref(),
            Some("https://www.redtube.com/media/hls?s=abc")
        );
        assert_eq!(
            remote_hls_endpoint(PORNHUB_PAGE.as_bytes(), "https://x"),
            None
        );
        assert!(page_hls(REDTUBE_PAGE.as_bytes()).is_empty());
    }

    #[test]
    fn remote_answer_sorts_by_quality() {
        assert_eq!(
            remote_hls(REMOTE_ANSWER.as_bytes()),
            vec![
                "https://cdn/720P/master.m3u8",
                "https://cdn/480P/master.m3u8"
            ]
        );
    }

    #[test]
    fn missing_or_broken_config_yields_nothing() {
        assert!(page_hls(b"<html>no player</html>").is_empty());
        assert!(page_hls(br#""mediaDefinitions":[{"format":"hls","#).is_empty());
        assert!(remote_hls(b"not json").is_empty());
    }

    fn stub_get(_: &[u8]) -> Result<VideoResponse, AppError> {
        Ok(serde_json::from_value(serde_json::json!({
            "success": true,
            "data": {"title": "t", "id": "1", "models": [], "tags": []},
            "source": "test",
            "assets": [],
        }))
        .unwrap())
    }

    fn reply(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    async fn get_from(server: Vec<Vec<u8>>) -> (FetchService, String, String) {
        let (addr, _) = crate::fetch::test_support::scripted_server(server).await;
        let origin = format!("http://{addr}");
        (
            crate::fetch::test_support::plain_fetch(),
            format!("{origin}/123"),
            origin,
        )
    }

    const KEY: &str = "v2:video:test";

    #[tokio::test]
    async fn get_with_failed_remote_fetch_is_not_cached() {
        let (fetch, url, origin) = get_from(vec![
            reply("200 OK", REDTUBE_PAGE),
            reply("500 Internal Server Error", ""),
            reply("200 OK", REDTUBE_PAGE),
            reply("200 OK", REMOTE_ANSWER),
        ])
        .await;

        let first = fetch_get_with_remote_hls(&fetch, KEY, &url, &origin, stub_get)
            .await
            .unwrap();
        assert!(first.assets.is_empty());
        assert!(fetch.cached::<VideoResponse>(KEY).await.is_none());

        let second = fetch_get_with_remote_hls(&fetch, KEY, &url, &origin, stub_get)
            .await
            .unwrap();
        assert_eq!(second.assets.len(), 2);
        let cached = fetch.cached::<VideoResponse>(KEY).await.unwrap();
        assert_eq!(cached.assets, second.assets);
    }

    #[tokio::test]
    async fn get_with_malformed_remote_answer_is_not_cached() {
        let (fetch, url, origin) = get_from(vec![
            reply("200 OK", REDTUBE_PAGE),
            reply("200 OK", "not json"),
        ])
        .await;
        let res = fetch_get_with_remote_hls(&fetch, KEY, &url, &origin, stub_get)
            .await
            .unwrap();
        assert!(res.assets.is_empty());
        assert!(fetch.cached::<VideoResponse>(KEY).await.is_none());
    }

    #[tokio::test]
    async fn get_whose_remote_endpoint_is_a_client_error_is_not_cached() {
        let (fetch, url, origin) = get_from(vec![
            reply("200 OK", REDTUBE_PAGE),
            reply("404 Not Found", ""),
        ])
        .await;
        let res = fetch_get_with_remote_hls(&fetch, KEY, &url, &origin, stub_get)
            .await
            .unwrap();
        assert!(res.assets.is_empty());
        assert!(fetch.cached::<VideoResponse>(KEY).await.is_none());
    }

    #[tokio::test]
    async fn get_after_a_rate_limited_endpoint_caches_the_next_success() {
        let (fetch, url, origin) = get_from(vec![
            reply("200 OK", REDTUBE_PAGE),
            reply("429 Too Many Requests", ""),
            reply("200 OK", REDTUBE_PAGE),
            reply("200 OK", REMOTE_ANSWER),
        ])
        .await;

        let first = fetch_get_with_remote_hls(&fetch, KEY, &url, &origin, stub_get)
            .await
            .unwrap();
        assert!(first.assets.is_empty());
        assert!(fetch.cached::<VideoResponse>(KEY).await.is_none());

        let second = fetch_get_with_remote_hls(&fetch, KEY, &url, &origin, stub_get)
            .await
            .unwrap();
        assert_eq!(second.assets.len(), 2);
        let cached = fetch.cached::<VideoResponse>(KEY).await.unwrap();
        assert_eq!(cached.assets, second.assets);
    }
}
