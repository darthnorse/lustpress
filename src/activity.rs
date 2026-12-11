use crate::config::parse_bool_env;
use crate::providers::listing::{WebSite, parse_page};
use crate::providers::{eporner, pornhub, redtube, txxx, xhamster, xnxx, xvideos, youporn};
use axum::body::Body;
use axum::extract::{ConnectInfo, Query, Request, State};
use axum::http::Uri;
use axum::middleware::Next;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const QUEUE_LINES: usize = 1024;
const MAX_FIELD_CHARS: usize = 512;

/// Append-only JSON-lines log of searches, listings and plays (`ACTIVITY_LOG`).
/// Lines go through a bounded queue to one writer task, so a slow or failing disk
/// never holds up a request: a full queue drops the line with a warning.
#[derive(Clone, Default)]
pub struct ActivityLog {
    tx: Option<mpsc::Sender<String>>,
    writer: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl ActivityLog {
    /// A file that cannot be opened disables the log instead of failing startup.
    pub fn open(path: &Path) -> Self {
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = match options.open(path) {
            Ok(file) => tokio::fs::File::from_std(file),
            Err(err) => {
                tracing::warn!(path = %path.display(), "Activity log disabled: {err}");
                return Self::default();
            }
        };
        let (tx, mut rx) = mpsc::channel::<String>(QUEUE_LINES);
        let writer = tokio::spawn(async move {
            let mut file = file;
            while let Some(line) = rx.recv().await {
                if let Err(err) = append_line(&mut file, &line).await {
                    tracing::warn!("Activity log write failed: {err}");
                }
            }
        });
        Self {
            tx: Some(tx),
            writer: Arc::new(Mutex::new(Some(writer))),
        }
    }

    /// The writer task, which ends once every clone of the log is dropped and the queued
    /// lines are written. Await it after the server stops so shutdown doesn't lose them.
    pub fn take_writer(&self) -> Option<JoinHandle<()>> {
        self.writer.lock().ok()?.take()
    }

    fn enabled(&self) -> bool {
        self.tx.is_some()
    }

    fn append(&self, entry: &Entry) {
        let Some(tx) = &self.tx else { return };
        match serde_json::to_string(entry) {
            Ok(mut line) => {
                line.push('\n');
                if tx.try_send(line).is_err() {
                    tracing::warn!("Activity log queue full or closed; entry dropped");
                }
            }
            Err(err) => tracing::warn!("Activity log entry not serializable: {err}"),
        }
    }
}

async fn append_line(file: &mut tokio::fs::File, line: &str) -> std::io::Result<()> {
    file.write_all(line.as_bytes()).await?;
    file.flush().await
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Search,
    Tag,
    Performer,
    Category,
    Uploader,
    Play,
}

#[derive(Serialize)]
struct Entry {
    ts: String,
    client: String,
    site: String,
    kind: Kind,
    value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    ok: Option<bool>,
}

/// A request worth logging, as known before the handler runs.
#[derive(Debug, PartialEq)]
struct Activity {
    site: String,
    kind: Kind,
    /// The search key, or the category, uploader or video id.
    value: String,
    url: String,
}

/// A query the handlers would reject (a duplicate key, say) parses as empty and is not logged.
#[derive(Default, Deserialize)]
struct Params {
    key: Option<String>,
    id: Option<String>,
    page: Option<String>,
    via: Option<String>,
    play: Option<String>,
}

/// Only first pages of searches and listings are logged, so paging through results doesn't
/// repeat the entry. Requests for routes a site doesn't have resolve no URL and are not logged.
fn classify(uri: &Uri) -> Option<Activity> {
    let (site, route) = uri.path().strip_prefix('/')?.split_once('/')?;
    let Query(params) = Query::<Params>::try_from_uri(uri).unwrap_or_default();
    let first_page = parse_page(params.page.as_deref()) == 1;
    let (kind, value) = match route {
        "search" if first_page => {
            let kind = match params.via.as_deref() {
                Some("tag") => Kind::Tag,
                Some("performer") => Kind::Performer,
                _ => Kind::Search,
            };
            (kind, params.key?)
        }
        "category" if first_page => (Kind::Category, params.id?),
        "uploader" if first_page => (Kind::Uploader, params.id?),
        "get" if params.play.as_deref().is_some_and(parse_bool_env) => (Kind::Play, params.id?),
        _ => return None,
    };
    if value.is_empty() {
        return None;
    }
    let url = site_url(site, kind, &value)?;
    Some(Activity {
        site: site.to_string(),
        kind,
        value,
        url,
    })
}

fn site_url(site: &str, kind: Kind, value: &str) -> Option<String> {
    match kind {
        Kind::Search | Kind::Tag | Kind::Performer => search_url(site, value),
        Kind::Category | Kind::Uploader => listing_url(site, kind, value),
        Kind::Play => video_url(site, value),
    }
}

fn search_url(site: &str, key: &str) -> Option<String> {
    Some(match site {
        "pornhub" => pornhub::search_url(key, 1),
        "xnxx" => xnxx::search_url(key, 1),
        "redtube" => redtube::search_url(key, 1),
        "xvideos" => xvideos::search_url(key, 1),
        "xhamster" => xhamster::search_url(key, 1),
        "youporn" => youporn::search_url(key, 1),
        "eporner" => eporner::search_url(key, 1),
        "txxx" => txxx::search_api_url(key, 1),
        _ => return None,
    })
}

fn listing_url(site: &str, kind: Kind, id: &str) -> Option<String> {
    fn web_url<S: WebSite>(kind: Kind, id: &str) -> String {
        if kind == Kind::Category {
            S::category_url(id, 1)
        } else {
            S::uploader_url(id, 1)
        }
    }
    Some(match site {
        "pornhub" => web_url::<pornhub::Site>(kind, id),
        "xnxx" => web_url::<xnxx::Site>(kind, id),
        "redtube" => web_url::<redtube::Site>(kind, id),
        "xvideos" => web_url::<xvideos::Site>(kind, id),
        "youporn" => web_url::<youporn::Site>(kind, id),
        _ => return None,
    })
}

fn video_url(site: &str, id: &str) -> Option<String> {
    Some(match site {
        "pornhub" => pornhub::build_pornhub_url(id),
        "xnxx" => xnxx::build_xnxx_url(id),
        "redtube" => redtube::build_redtube_url(id),
        "xvideos" => xvideos::build_xvideos_url(id),
        "xhamster" => xhamster::build_xhamster_url(id),
        "youporn" => youporn::build_youporn_url(id),
        "eporner" => eporner::build_eporner_api_get_url(id),
        "txxx" => txxx::get_api_url(id).unwrap_or_default(),
        _ => return None,
    })
}

#[derive(Deserialize)]
struct PlayedVideo {
    data: PlayedData,
    source: String,
}

#[derive(Deserialize)]
struct PlayedData {
    title: String,
}

/// Buffers a played video's JSON for its title and page URL (eporner and txxx fetch an API
/// URL, but answer with the video page as `source`). The body is already in memory, so
/// buffering costs a copy, not a wait.
async fn read_played(response: Response) -> (Response, Option<PlayedVideo>) {
    let (parts, body) = response.into_parts();
    match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) => {
            let played = serde_json::from_slice(&bytes).ok();
            (Response::from_parts(parts, Body::from(bytes)), played)
        }
        Err(err) => {
            tracing::warn!("Activity log could not read a played video: {err}");
            (Response::from_parts(parts, Body::empty()), None)
        }
    }
}

/// Middleware: logs searches, tag/performer searches (`via`), category and uploader
/// listings and plays (`get` with `play=1`), from cache or upstream alike, with
/// `"ok":false` when the request failed.
pub async fn record(State(log): State<ActivityLog>, req: Request, next: Next) -> Response {
    if !log.enabled() {
        return next.run(req).await;
    }
    let Some(activity) = classify(req.uri()) else {
        return next.run(req).await;
    };
    let client = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or_else(|| "unknown".to_string(), |info| info.0.ip().to_string());

    let mut response = next.run(req).await;
    let ok = response.status().is_success();
    let Activity {
        site,
        kind,
        value,
        mut url,
    } = activity;
    let mut entry_value = value.clone();
    let mut title = None;
    if kind == Kind::Play && ok {
        let played;
        (response, played) = read_played(response).await;
        if let Some(played) = played {
            entry_value.clone_from(&played.data.title);
            title = Some(played.data.title);
            url = played.source;
        }
    }

    log.append(&Entry {
        ts: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        client,
        site,
        kind,
        value: capped(entry_value),
        id: matches!(kind, Kind::Category | Kind::Uploader | Kind::Play).then(|| capped(value)),
        title: title.map(capped),
        url: capped(url),
        ok: (!ok).then_some(false),
    });
    response
}

fn capped(mut text: String) -> String {
    if let Some((end, _)) = text.char_indices().nth(MAX_FIELD_CHARS) {
        text.truncate(end);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::model::{SearchItem, SearchResponse, VideoDetails, VideoResponse};
    use crate::state::AppState;
    use axum::http::StatusCode;
    use serde_json::Value;
    use std::path::PathBuf;
    use tower::ServiceExt;

    fn classify_str(uri: &str) -> Option<Activity> {
        classify(&uri.parse().unwrap())
    }

    fn kind_of(uri: &str) -> Option<Kind> {
        classify_str(uri).map(|a| a.kind)
    }

    #[test]
    fn searches_are_logged_by_via() {
        assert_eq!(kind_of("/pornhub/search?key=milf"), Some(Kind::Search));
        assert_eq!(kind_of("/xnxx/search?key=a&via=tag"), Some(Kind::Tag));
        assert_eq!(
            kind_of("/txxx/search?key=a&via=performer"),
            Some(Kind::Performer)
        );
        assert_eq!(
            kind_of("/eporner/search?key=a&via=other"),
            Some(Kind::Search)
        );
    }

    #[test]
    fn listings_are_logged_on_sites_that_have_them() {
        assert_eq!(kind_of("/pornhub/category?id=17"), Some(Kind::Category));
        assert_eq!(
            kind_of("/xvideos/uploader?id=pornstars/x"),
            Some(Kind::Uploader)
        );
        assert_eq!(kind_of("/xhamster/category?id=17"), None);
        assert_eq!(kind_of("/nosuchsite/search?key=a"), None);
    }

    #[test]
    fn only_first_pages_are_logged() {
        assert_eq!(kind_of("/pornhub/search?key=a&page=1"), Some(Kind::Search));
        assert_eq!(kind_of("/pornhub/search?key=a&page=2"), None);
        assert_eq!(kind_of("/pornhub/category?id=17&page=3"), None);
        assert_eq!(kind_of("/pornhub/uploader?id=model/x&page=2"), None);
    }

    #[test]
    fn plays_are_logged_whatever_the_page() {
        assert_eq!(
            kind_of("/pornhub/get?id=abc&play=1&page=2"),
            Some(Kind::Play)
        );
    }

    #[test]
    fn only_plays_of_get_are_logged() {
        assert_eq!(kind_of("/pornhub/get?id=abc"), None);
        assert_eq!(kind_of("/pornhub/get?id=abc&play=0"), None);
        assert_eq!(kind_of("/pornhub/get?id=abc&play=1"), Some(Kind::Play));
        assert_eq!(kind_of("/pornhub/related?id=abc&play=1"), None);
        assert_eq!(kind_of("/pornhub/front"), None);
        assert_eq!(kind_of("/pornhub/newest"), None);
        assert_eq!(kind_of("/pornhub/search?key="), None);
        assert_eq!(kind_of("/pornhub/search"), None);
    }

    #[test]
    fn urls_are_the_site_pages_lustpress_fetches() {
        let activity = classify_str("/pornhub/search?key=a+b&via=tag").unwrap();
        assert_eq!(activity.value, "a b");
        assert_eq!(
            activity.url,
            "https://www.pornhub.com/video/search?search=a+b"
        );
        let activity = classify_str("/pornhub/category?id=17").unwrap();
        assert_eq!(activity.url, "https://www.pornhub.com/video?c=17");
        let activity = classify_str("/pornhub/uploader?id=model/x").unwrap();
        assert_eq!(activity.url, "https://www.pornhub.com/model/x/videos");
    }

    fn temp_log() -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lustpress-activity-{}-{nanos}.jsonl",
            std::process::id()
        ))
    }

    async fn state_logging_to(path: Option<PathBuf>) -> AppState {
        let mut config = Config::from_env().unwrap();
        config.redis_url = None;
        config.activity_log = path;
        AppState::new(config).await.unwrap()
    }

    async fn call(router: &axum::Router, uri: &str) -> (StatusCode, Vec<u8>) {
        let response = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(uri)
                    .extension(ConnectInfo(SocketAddr::from(([10, 1, 2, 3], 5555))))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, body.to_vec())
    }

    async fn wait_for_lines(path: &Path, count: usize) -> Vec<Value> {
        for _ in 0..200 {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            let lines: Vec<Value> = text
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            if lines.len() >= count {
                return lines;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("activity log never reached {count} lines");
    }

    const VIDEO_ID: &str = "ph6484dd996d97a";

    async fn cache_video(state: &AppState) {
        let video = VideoResponse {
            success: true,
            data: VideoDetails {
                title: "A \"quoted\" title".to_string(),
                id: VIDEO_ID.to_string(),
                image: None,
                duration: None,
                views: None,
                rating: None,
                uploaded: None,
                upvoted: None,
                downvoted: None,
                channel: None,
                uploader: None,
                models: Vec::new(),
                tags: Vec::new(),
            },
            source: pornhub::build_pornhub_url(VIDEO_ID),
            assets: Vec::new(),
        };
        let url = pornhub::build_pornhub_url(VIDEO_ID);
        state.fetch.store(&format!("v2:video:{url}"), &video).await;
    }

    async fn cache_search(state: &AppState, key: &str, page: u32) {
        let url = pornhub::search_url(key, page);
        let list = SearchResponse {
            success: true,
            data: vec![SearchItem {
                link: "https://www.pornhub.com/view_video.php?viewkey=x".to_string(),
                id: "x".to_string(),
                title: Some("x".to_string()),
                image: None,
                duration: None,
                rating: None,
                views: None,
                uploader: None,
                video: None,
            }],
            source: url.clone(),
        };
        state.fetch.store(&format!("v2:list:{url}"), &list).await;
    }

    #[tokio::test]
    async fn cached_plays_and_searches_are_logged_and_via_and_play_change_nothing_else() {
        let path = temp_log();
        let state = state_logging_to(Some(path.clone())).await;
        cache_video(&state).await;
        cache_search(&state, "a b", 1).await;
        cache_search(&state, "a b", 2).await;
        let app = crate::routes::create_router(state);

        let details = call(&app, &format!("/pornhub/get?id={VIDEO_ID}")).await;
        let played = call(&app, &format!("/pornhub/get?id={VIDEO_ID}&play=1")).await;
        assert_eq!(details.0, StatusCode::OK);
        assert_eq!(played, details, "play=1 must not change the response");

        let typed = call(&app, "/pornhub/search?key=a+b").await;
        let tag = call(&app, "/pornhub/search?key=a+b&via=tag").await;
        let paged = call(&app, "/pornhub/search?key=a+b&page=2&via=tag").await;
        assert_eq!(typed.0, StatusCode::OK);
        assert_eq!(tag, typed, "via must not change the response");
        assert_eq!(paged.0, StatusCode::OK, "page 2 came from the cache");

        let rejected = call(&app, "/pornhub/uploader?id=pornstar/x").await;
        assert_eq!(rejected.0, StatusCode::BAD_REQUEST);

        let lines = wait_for_lines(&path, 4).await;
        std::fs::remove_file(&path).ok();
        assert_eq!(lines.len(), 4, "{lines:?}");

        let play = &lines[0];
        assert_eq!(play["kind"], "play");
        assert_eq!(play["site"], "pornhub");
        assert_eq!(play["client"], "10.1.2.3");
        assert_eq!(play["value"], "A \"quoted\" title");
        assert_eq!(play["title"], "A \"quoted\" title");
        assert_eq!(play["id"], VIDEO_ID);
        assert_eq!(play["url"], pornhub::build_pornhub_url(VIDEO_ID));
        assert!(play.get("ok").is_none());
        let ts = play["ts"].as_str().unwrap();
        assert!(
            chrono::NaiveDateTime::parse_from_str(ts, "%Y-%m-%dT%H:%M:%SZ").is_ok(),
            "{ts}"
        );

        assert_eq!(lines[1]["kind"], "search");
        assert_eq!(lines[1]["value"], "a b");
        assert!(lines[1].get("id").is_none());
        assert_eq!(lines[2]["kind"], "tag");
        assert_eq!(
            lines[2]["url"],
            "https://www.pornhub.com/video/search?search=a+b"
        );

        let failed = &lines[3];
        assert_eq!(failed["kind"], "uploader");
        assert_eq!(failed["id"], "pornstar/x");
        assert_eq!(failed["ok"], false);
    }

    #[tokio::test]
    async fn a_txxx_play_with_a_bad_id_is_logged_as_failed() {
        let path = temp_log();
        let app = crate::routes::create_router(state_logging_to(Some(path.clone())).await);
        let played = call(&app, "/txxx/get?id=abc&play=1").await;
        assert_eq!(played.0, StatusCode::BAD_REQUEST);

        let lines = wait_for_lines(&path, 1).await;
        std::fs::remove_file(&path).ok();
        assert_eq!(lines[0]["kind"], "play");
        assert_eq!(lines[0]["id"], "abc");
        assert_eq!(lines[0]["url"], "");
        assert_eq!(lines[0]["ok"], false);
    }

    #[tokio::test]
    async fn long_values_are_truncated_on_a_char_boundary() {
        let path = temp_log();
        let app = crate::routes::create_router(state_logging_to(Some(path.clone())).await);
        let id = format!("pornstar/{}", "%C3%A9".repeat(600));
        let rejected = call(&app, &format!("/pornhub/uploader?id={id}")).await;
        assert_eq!(rejected.0, StatusCode::BAD_REQUEST);

        let lines = wait_for_lines(&path, 1).await;
        std::fs::remove_file(&path).ok();
        for field in ["value", "id", "url"] {
            let text = lines[0][field].as_str().unwrap();
            assert_eq!(text.chars().count(), MAX_FIELD_CHARS, "{field}");
        }
        assert!(lines[0]["value"].as_str().unwrap().ends_with('\u{e9}'));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_log_file_is_private_to_its_owner() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_log();
        let log = ActivityLog::open(&path);
        assert!(log.enabled());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        std::fs::remove_file(&path).ok();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[tokio::test]
    async fn unset_activity_log_writes_nothing() {
        let state = state_logging_to(None).await;
        assert!(!state.activity.enabled());
        cache_video(&state).await;
        let played = call(
            &crate::routes::create_router(state),
            &format!("/pornhub/get?id={VIDEO_ID}&play=1"),
        )
        .await;
        assert_eq!(played.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn an_unopenable_log_disables_logging() {
        let log = ActivityLog::open(Path::new("/nonexistent-dir/activity.jsonl"));
        assert!(!log.enabled());
    }
}
