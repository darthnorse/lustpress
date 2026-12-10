use super::{BASE_URL, build_xnxx_url};
use crate::error::AppError;
use crate::model::{
    CategoriesResponse, Category, SearchItem, SearchResponse, StringOrNum, Uploader, VideoDetails,
    VideoResponse,
};
use crate::providers::listing::is_valid_path_id;
use crate::util::{
    absent, capture_group, decode_entities, elem_first, is_valid_id, iso_date, second_to_minute,
    select_all, select_first, slice_before_footer, slice_head_meta, slice_list_window,
    slice_tag_window, static_regex, static_selector,
};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use std::sync::LazyLock;

pub const ACCOUNT_KIND: &str = "porn-maker";

static SEL_OG_URL: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:url']"));
static SEL_OG_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:title']"));
static SEL_OG_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:image']"));
static SEL_OG_DURATION: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:duration']"));
static SEL_METADATA: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.metadata"));
static SEL_RATING: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.rating-box"));
static SEL_JSON_LD: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("script[type='application/ld+json']"));
static SEL_VOTE_ACTIONS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.vote-actions span.value"));
static SEL_TAGS: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("a.is-keyword"));
static SEL_MODELS: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("a.is-pornstar"));
static SEL_EMBED_INPUT: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("input#copy-video-embed"));
static SEL_UPLOADER: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.metadata a.free-plate"));

static SEL_CARD: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("div.thumb-block"));
static SEL_CARD_LINK: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("div.thumb a"));
static SEL_CARD_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.thumb-under a[title]"));
static SEL_CARD_IMG: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("img"));
static SEL_CARD_METADATA: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector(".metadata"));
static SEL_CARD_LEFT: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("span.left"));
static SEL_CARD_RIGHT: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("span.right"));
static SEL_CARD_RATING: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.right span.superfluous"));

static RE_THUMB_SLIDE: LazyLock<Option<Regex>> =
    LazyLock::new(|| static_regex(r#"html5player\.setThumbSlideBig\((?:'|")?(.*?)(?:'|")?\)"#));
static RE_THUMB_169: LazyLock<Option<Regex>> =
    LazyLock::new(|| static_regex(r#"html5player\.setThumbUrl169\((?:'|")?(.*?)(?:'|")?\)"#));
static RE_VIDEO_URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| static_regex(r#"html5player\.setVideoUrlHigh\((?:'|")?(.*?)(?:'|")?\)"#));
static RE_VIDEO_HLS: LazyLock<Option<Regex>> =
    LazyLock::new(|| static_regex(r#"html5player\.setVideoHLS\((?:'|")?(.*?)(?:'|")?\)"#));
static RE_VIDEO_RELATED: LazyLock<Option<Regex>> =
    LazyLock::new(|| static_regex(r#"(?s)var video_related\s*=\s*(\[.*?\]);"#));
static RE_IFRAME_SRC: LazyLock<Option<Regex>> = LazyLock::new(|| static_regex(r#"src="([^"]+)""#));
static RE_CURRENT_PAGE: LazyLock<Option<Regex>> =
    LazyLock::new(|| static_regex(r#"<a class="(?:active|current)" href=""[^>]*>(\d+)<"#));
static RE_METADATA_VIEWS: LazyLock<Option<Regex>> =
    LazyLock::new(|| static_regex(r"-\s*(\d[\d,]*)\s*$"));
static RE_LD_VIEWS: LazyLock<Option<Regex>> =
    LazyLock::new(|| static_regex(r#""userInteractionCount"\s*:\s*(\d+)"#));

#[derive(Debug, Deserialize)]
pub struct XnxxRelatedRaw {
    #[serde(default)]
    pub u: String,
    #[serde(default)]
    pub t: String,
    #[serde(default)]
    pub i: String,
    #[serde(default)]
    pub d: String,
    #[serde(default)]
    pub n: String,
    #[serde(default)]
    pub r: String,
    pub id: Option<StringOrNum>,
}

#[derive(Debug, Deserialize)]
struct XnxxAccountVideos {
    #[serde(default)]
    videos: Vec<XnxxAccountVideo>,
}

#[derive(Debug, Deserialize)]
struct XnxxAccountVideo {
    #[serde(default)]
    eid: String,
    #[serde(default)]
    u: String,
    #[serde(default)]
    i: String,
    #[serde(default)]
    tf: String,
    #[serde(default)]
    t: String,
    #[serde(default)]
    d: String,
    #[serde(default)]
    n: String,
    #[serde(default)]
    r: String,
}

#[derive(Debug, Deserialize)]
struct XnxxMenuCategory {
    #[serde(default)]
    label: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    weight: f64,
    #[serde(rename = "type", default)]
    kind: String,
}

/// Canonical `video-{eid}/{slug}` id, also for today's selection's
/// `video-{eid}/{n}/{THUMBNUM|n}/{slug}` hrefs. XNXX redirects any slug to the real one, so
/// characters `is_valid_id` rejects (trailing or doubled dots, spaces) are replaced.
pub fn video_id(href: &str) -> Option<String> {
    let mut segments = href.trim_matches('/').split('/');
    let first = segments.next().filter(|s| {
        s.strip_prefix("video-")
            .is_some_and(|eid| !eid.is_empty() && eid.bytes().all(|b| b.is_ascii_alphanumeric()))
    })?;
    let slug: String = segments
        .next_back()?
        .trim_end_matches('.')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if slug.is_empty() {
        return None;
    }
    Some(format!("{first}/{slug}"))
}

fn text_of(el: ElementRef<'_>) -> Option<String> {
    absent(&el.text().collect::<String>())
}

fn own_text(el: ElementRef<'_>) -> Option<String> {
    let text: String = el
        .children()
        .filter_map(|node| node.value().as_text().map(|t| t.to_string()))
        .collect();
    absent(&text)
}

fn group_thousands(digits: &str) -> String {
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn slice_xnxx_get_head(html: &str) -> Option<&str> {
    slice_head_meta(html, &["property=\"og:", "application/ld+json"])
}

fn slice_xnxx_get_details(html: &str) -> Option<&str> {
    slice_tag_window(
        html,
        &[
            "class=\"video-title\"",
            "class=\"metadata\"",
            "class=\"rating-box",
            "span class=\"vote-actions\"",
            "class=\"is-keyword\"",
            "class=\"is-pornstar\"",
            "id=\"copy-video-embed\"",
        ],
        &[
            "var video_related",
            "html5player.",
            "<div id=\"footer\"",
            "id=\"footer\"",
            "<footer",
        ],
    )
}

pub(crate) fn slice_xnxx_search(html: &str) -> &str {
    slice_list_window(
        html,
        &[
            "class=\"mozaique",
            "class=\"video-listing",
            "class=\"thumb-block",
        ],
        &["class=\"pagination", "<div id=\"footer\"", "<footer"],
    )
}

fn extract_uploader(doc: &Html) -> Option<Uploader> {
    let link = select_first(doc, &SEL_UPLOADER)?;
    let id = link.value().attr("href")?.trim_matches('/').to_string();
    if !is_valid_path_id(&id, &[ACCOUNT_KIND]) {
        return None;
    }
    Some(Uploader {
        name: text_of(link)?,
        id,
    })
}

fn extract_views(html_str: &str, details_doc: &Html) -> Option<String> {
    select_first(details_doc, &SEL_METADATA)
        .map(|el| el.text().collect::<String>())
        .and_then(|text| capture_group(&RE_METADATA_VIEWS, text.trim(), 1).map(str::to_string))
        .or_else(|| capture_group(&RE_LD_VIEWS, html_str, 1).map(group_thousands))
}

fn extract_xnxx_get(html_str: &str, head_doc: &Html, details_doc: &Html) -> Option<VideoResponse> {
    let link = select_first(head_doc, &SEL_OG_URL)
        .and_then(|el| el.value().attr("content"))
        .and_then(absent)?;

    let id = link.split(".com/").nth(1).and_then(video_id)?;

    let title = select_first(head_doc, &SEL_OG_TITLE)
        .and_then(|el| el.value().attr("content"))
        .and_then(absent)?;

    let image = select_first(head_doc, &SEL_OG_IMAGE)
        .and_then(|el| el.value().attr("content"))
        .and_then(absent);

    let duration = select_first(head_doc, &SEL_OG_DURATION)
        .and_then(|el| el.value().attr("content"))
        .and_then(|v| v.parse::<u64>().ok())
        .map(second_to_minute);

    let uploaded = select_first(head_doc, &SEL_JSON_LD).and_then(|script| {
        let text: String = script.text().collect();
        let pos = text.find("uploadDate")?;
        let raw = text.get(pos..)?.split('"').nth(2)?;
        absent(iso_date(raw))
    });

    let mut votes = select_all(details_doc, &SEL_VOTE_ACTIONS).map(text_of);
    let upvoted = votes.next().flatten();
    let downvoted = votes.next().flatten();

    let script_url = |re: &Option<Regex>| {
        capture_group(re, html_str, 1)
            .map(|s| s.trim_matches('\'').trim_matches('"'))
            .and_then(absent)
    };

    let embed = select_first(details_doc, &SEL_EMBED_INPUT)
        .and_then(|el| el.value().attr("value"))
        .and_then(|val| capture_group(&RE_IFRAME_SRC, val, 1))
        .and_then(absent);

    let tags: Vec<String> = select_all(details_doc, &SEL_TAGS)
        .filter_map(text_of)
        .collect();

    let models: Vec<String> = select_all(details_doc, &SEL_MODELS)
        .filter_map(text_of)
        .collect();

    let assets: Vec<String> = [
        embed,
        script_url(&RE_THUMB_SLIDE),
        script_url(&RE_THUMB_169),
        script_url(&RE_VIDEO_URL),
        script_url(&RE_VIDEO_HLS),
    ]
    .into_iter()
    .flatten()
    .collect();

    Some(VideoResponse {
        success: true,
        data: VideoDetails {
            title,
            id,
            image,
            duration,
            views: extract_views(html_str, details_doc),
            rating: select_first(details_doc, &SEL_RATING).and_then(text_of),
            uploaded,
            upvoted,
            downvoted,
            channel: None,
            uploader: extract_uploader(details_doc),
            models,
            tags,
        },
        source: link,
        assets,
    })
}

pub fn parse_xnxx_get(body: &[u8]) -> Result<VideoResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);

    if let (Some(head_slice), Some(details_slice)) = (
        slice_xnxx_get_head(&html_str),
        slice_xnxx_get_details(&html_str),
    ) {
        let head_doc = Html::parse_document(head_slice);
        let details_doc = Html::parse_document(details_slice);
        let res = extract_xnxx_get(&html_str, &head_doc, &details_doc);
        drop(head_doc);
        drop(details_doc);

        if let Some(res) = res {
            return Ok(res);
        }
    }

    let document = Html::parse_document(slice_before_footer(&html_str));
    extract_xnxx_get(&html_str, &document, &document)
        .ok_or_else(|| AppError::Scraper("No video found".to_string()))
}

fn video_item(id: String) -> SearchItem {
    SearchItem {
        link: build_xnxx_url(&id),
        id,
        title: None,
        image: None,
        duration: None,
        rating: None,
        views: None,
        uploader: None,
        video: None,
    }
}

fn extract_card(card: ElementRef<'_>) -> Option<SearchItem> {
    let id = elem_first(&card, &SEL_CARD_LINK)
        .and_then(|a| a.value().attr("href"))
        .and_then(video_id)?;

    let img = elem_first(&card, &SEL_CARD_IMG);
    let image = img
        .and_then(|img| {
            img.value()
                .attr("data-src")
                .or_else(|| img.value().attr("src"))
        })
        .and_then(absent)
        .map(|src| src.replace("THUMBNUM", "1"));
    let embed_id = img
        .and_then(|img| img.value().attr("data-videoid"))
        .or_else(|| {
            card.value()
                .attr("id")
                .and_then(|id| id.strip_prefix("video-thumb-"))
        });

    let metadata = elem_first(&card, &SEL_CARD_METADATA);
    let duration = metadata.and_then(|m| {
        elem_first(&m, &SEL_CARD_LEFT)
            .and_then(own_text)
            .or_else(|| own_text(m))
    });

    Some(SearchItem {
        title: elem_first(&card, &SEL_CARD_TITLE)
            .and_then(|a| a.value().attr("title"))
            .and_then(absent),
        image,
        duration,
        views: metadata
            .and_then(|m| elem_first(&m, &SEL_CARD_RIGHT))
            .and_then(own_text),
        rating: metadata
            .and_then(|m| elem_first(&m, &SEL_CARD_RATING))
            .and_then(text_of),
        video: embed_id.map(|e| format!("{BASE_URL}/embedframe/{e}")),
        ..video_item(id)
    })
}

fn extract_xnxx_list_items(document: &Html) -> Vec<SearchItem> {
    select_all(document, &SEL_CARD)
        .filter_map(extract_card)
        .collect()
}

fn shown_page(html: &str) -> Option<u32> {
    capture_group(&RE_CURRENT_PAGE, html, 1).and_then(|n| n.parse().ok())
}

pub fn parse_xnxx_list(body: &[u8], url: &str, page: u32) -> Result<SearchResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);
    let clamped_past_end = shown_page(&html_str).is_some_and(|shown| shown < page);

    let items = if clamped_past_end {
        Vec::new()
    } else {
        let sliced = slice_xnxx_search(&html_str);
        let mut items = {
            let document = Html::parse_document(sliced);
            extract_xnxx_list_items(&document)
        };
        if items.is_empty() && sliced.len() < html_str.len() {
            let full_doc = Html::parse_document(&html_str);
            items = extract_xnxx_list_items(&full_doc);
        }
        items
    };

    Ok(SearchResponse {
        success: true,
        data: items,
        source: url.to_string(),
    })
}

pub fn parse_xnxx_categories(body: &[u8], url: &str) -> Result<CategoriesResponse, AppError> {
    const MARKER: &str = "\"categories\":[";
    let html_str = String::from_utf8_lossy(body);
    let json = html_str
        .find(MARKER)
        .and_then(|pos| html_str.get(pos + MARKER.len() - 1..))
        .ok_or_else(|| AppError::Scraper("No categories found".to_string()))?;

    let mut menu: Vec<XnxxMenuCategory> = serde_json::Deserializer::from_str(json)
        .into_iter()
        .next()
        .ok_or_else(|| AppError::Scraper("No categories found".to_string()))?
        .map_err(|e| AppError::Scraper(format!("Failed to parse categories JSON: {e}")))?;
    menu.sort_by(|a, b| b.weight.total_cmp(&a.weight));

    let data: Vec<Category> = menu
        .into_iter()
        .filter(|c| c.kind == "cat")
        .filter_map(|c| {
            let id = c.url.strip_prefix("/search/")?;
            if !is_valid_id(id) {
                return None;
            }
            Some(Category {
                id: id.to_string(),
                name: absent(&c.label)?,
            })
        })
        .collect();

    if data.is_empty() {
        return Err(AppError::Scraper("No categories found".to_string()));
    }

    Ok(CategoriesResponse {
        success: true,
        data,
        source: url.to_string(),
    })
}

pub fn parse_xnxx_uploader(body: &[u8], url: &str) -> Result<SearchResponse, AppError> {
    let listing: XnxxAccountVideos = serde_json::from_slice(body)
        .map_err(|e| AppError::Scraper(format!("Failed to parse uploader videos JSON: {e}")))?;

    let data = listing
        .videos
        .into_iter()
        .filter_map(|video| {
            let slug = video.u.rsplit('/').next()?;
            let id = video_id(&format!("video-{}/{slug}", video.eid))?;
            Some(SearchItem {
                title: absent(&decode_entities(&video.tf)).or_else(|| absent(&video.t)),
                image: absent(&video.i),
                duration: absent(&video.d),
                rating: absent(&video.r),
                views: absent(&video.n),
                video: Some(format!("{BASE_URL}/embedframe/{}", video.eid)),
                ..video_item(id)
            })
        })
        .collect();

    Ok(SearchResponse {
        success: true,
        data,
        source: url.to_string(),
    })
}

pub fn parse_xnxx_related(body: &[u8], url: &str) -> Result<SearchResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);

    let related_json = capture_group(&RE_VIDEO_RELATED, &html_str, 1)
        .ok_or_else(|| AppError::Scraper("No result found".to_string()))?;

    let raw_list: Vec<XnxxRelatedRaw> = serde_json::from_str(related_json)
        .map_err(|e| AppError::Scraper(format!("Failed to parse related videos JSON: {e}")))?;

    let items: Vec<SearchItem> = raw_list
        .into_iter()
        .filter_map(|rel| {
            Some(SearchItem {
                title: absent(&rel.t),
                image: absent(&rel.i),
                duration: absent(&rel.d),
                rating: absent(&rel.r),
                views: absent(&rel.n),
                video: rel.id.map(|id| format!("{BASE_URL}/embedframe/{id}")),
                ..video_item(video_id(&rel.u)?)
            })
        })
        .collect();

    if items.is_empty() {
        return Err(AppError::Scraper("No result found".to_string()));
    }

    Ok(SearchResponse {
        success: true,
        data: items,
        source: url.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::listing::is_valid_path_id;

    #[test]
    fn test_xnxx_static_patterns_compile() {
        assert!(SEL_OG_URL.is_some());
        assert!(SEL_OG_TITLE.is_some());
        assert!(SEL_OG_IMAGE.is_some());
        assert!(SEL_OG_DURATION.is_some());
        assert!(SEL_METADATA.is_some());
        assert!(SEL_RATING.is_some());
        assert!(SEL_JSON_LD.is_some());
        assert!(SEL_VOTE_ACTIONS.is_some());
        assert!(SEL_TAGS.is_some());
        assert!(SEL_MODELS.is_some());
        assert!(SEL_EMBED_INPUT.is_some());
        assert!(SEL_UPLOADER.is_some());
        assert!(SEL_CARD.is_some());
        assert!(SEL_CARD_LINK.is_some());
        assert!(SEL_CARD_TITLE.is_some());
        assert!(SEL_CARD_IMG.is_some());
        assert!(SEL_CARD_METADATA.is_some());
        assert!(SEL_CARD_LEFT.is_some());
        assert!(SEL_CARD_RIGHT.is_some());
        assert!(SEL_CARD_RATING.is_some());
        assert!(RE_THUMB_SLIDE.is_some());
        assert!(RE_THUMB_169.is_some());
        assert!(RE_VIDEO_URL.is_some());
        assert!(RE_VIDEO_HLS.is_some());
        assert!(RE_VIDEO_RELATED.is_some());
        assert!(RE_IFRAME_SRC.is_some());
        assert!(RE_CURRENT_PAGE.is_some());
        assert!(RE_METADATA_VIEWS.is_some());
        assert!(RE_LD_VIEWS.is_some());
    }

    fn assert_no_none(value: &serde_json::Value) {
        match value {
            serde_json::Value::String(s) => assert!(s != "None" && !s.is_empty(), "{value}"),
            serde_json::Value::Array(items) => items.iter().for_each(assert_no_none),
            serde_json::Value::Object(map) => map.values().for_each(assert_no_none),
            _ => {}
        }
    }

    fn assert_list_items(res: &SearchResponse) {
        assert!(!res.data.is_empty());
        for item in &res.data {
            assert!(!item.id.starts_with('/'), "{}", item.id);
            assert!(crate::util::is_valid_id(&item.id), "{}", item.id);
            assert_eq!(build_xnxx_url(&item.id), item.link);
            assert!(item.title.as_deref().is_some_and(|t| !t.is_empty()));
            assert!(
                item.image
                    .as_deref()
                    .is_some_and(|i| !i.is_empty() && !i.contains("THUMBNUM"))
            );
        }
        assert_no_none(&serde_json::to_value(res).unwrap());
    }

    const XNXX_GET_HTML: &str = r##"<!DOCTYPE html>
<html>
<head>
    <meta property="og:title" content="Alone Time With Friends Mom" />
    <meta property="og:url" content="https://www.xnxx.com/video-1j3kx7c2/alone_time_with_friends_mom." />
    <meta property="og:duration" content="1080" />
    <meta property="og:image" content="https://thumb-cdn77.xnxx-cdn.com/a3774597-f355-4337-99fb-e7626e800d0c/6/xn_6_t.jpg" />
    <script type="application/ld+json">
    {"@context":"https://schema.org","@type":"VideoObject","name":"Alone Time With Friends Mom","uploadDate": "2026-11-02T13:13:56+00:00",
"interactionStatistic": {
"@type": "InteractionCounter",
"interactionType": { "@type": "WatchAction" },
"userInteractionCount": 7312845
}}
    </script>
</head>
<body class="video-page">
<div class="clear-infobar">
<div class="video-title-container">
<div class="video-title">
<strong>Alone Time With Friends Mom</strong>
</div>
<span class="metadata">
<a class="free-plate" href="/porn-maker/scott_stark">Scott Stark</a>
18min
<span class="superfluous"> - </span>
1080p
</span>
</div>
</div>
<div class="metadata-row video-metadata">
<div id="video-votes"><span class="metadata-btn metadata-btn-nobg"><span class="icon star-half"></span><span class="rating-box value">97.06%</span></span><span class="vote-actions"><a class="vote-action-good metadata-btn"><span class="icon thumb-up"></span><span class="value">67</span></a><a class="vote-action-bad metadata-btn"><span class="icon thumb-down"></span><span class="value">45</span></a></span></div>
</div>
<div class="metadata-row video-tags"><em><u>Tags:</u></em>&nbsp;&nbsp;
<a class="is-keyword" href="/search/cumshot">cumshot</a><a class="is-pornstar" href="/search/abby+rose">abby rose</a><a class="is-keyword" href="/search/household+fantasy">household fantasy</a><a class="is-pornstar" href="/search/scott+stark">scott stark</a>
</div>
<input id="copy-video-embed" type="text" readonly value="&lt;iframe src=&quot;https://www.xnxx.com/embedframe/ueitkthc9d5&quot;&gt;&lt;/iframe&gt;" />
<script>
    html5player.setVideoUrlHigh('https://mp4-cdn77.xnxx-cdn.com/3f12ce2c-a241-49bc-ab21-d3be18fda471/0/video_360p.mp4?secure=D54KC-WSpIzS-nDLbWC0iA==,1796514119');
    html5player.setVideoHLS('https://hls-cdn77.xnxx-cdn.com/3f12ce2c-a241-49bc-ab21-d3be18fda471/0/hls.m3u8?secure=abc==,1796514126');
    html5player.setThumbUrl169('https://thumb-cdn77.xnxx-cdn.com/3f12ce2c-a241-49bc-ab21-d3be18fda471/0/xn_1_p.jpg');
    html5player.setThumbSlideBig('https://thumb-cdn77.xnxx-cdn.com/3f12ce2c-a241-49bc-ab21-d3be18fda471/0/mozaique_full.jpg');
    var video_related=[{"id":74719135,"u":"\/video-18hhnjc0\/running_away..","i":"https:\/\/thumb-cdn77.xnxx-cdn.com\/0f5e6f03-e220-4391-bb43-b0df7f25d135\/0\/xn_9_t.jpg","t":"Running away","d":"4min","r":"100%","n":"50.6k"}];
</script>
<div id="footer"><div id="ad-footer"></div><div class="remove-ads">Ads by TrafficFactory</div></div>
</body>
</html>"##;

    const XNXX_GET_PROFILE_METADATA: &str = r##"<span class="metadata">
7min
<span class="superfluous"> - </span>
720p
- 130,287,744 <span class="icon-f icf-eye"></span>
</span>"##;

    const XNXX_SEARCH_HTML: &str = r##"<!DOCTYPE html>
<html><body>
<div class="pagination "><ul><li><a class="active" href="">1</a></li><li><a href="/search/hentai/1">2</a></li></ul></div>
<div class="mozaique cust-nb-cols">
<div id="video_1apas50f" data-id="78442709" data-eid="1apas50f"  class="thumb-block "><div class="thumb-inside"><div class="thumb"><a href="/video-1apas50f/hentai"><img src="https://assets-cdn77.xnxx-cdn.com/img/lightbox/lightbox-blank.gif"
data-src="https://thumb-cdn77.xnxx-cdn.com/c3f9f956-e043-4401-82d2-26390116f9ef/0/xn_20_t.jpg"
data-videoid="78442709"
id="pic_78442709" /></a></div></div><div class="thumb-under"><p><a href="/video-1apas50f/hentai" title="Hentai">Hentai</a></p><p class="metadata"><span class="right">
4.4M <span class="icon-f icf-eye"></span><span class="superfluous">100%</span></span>
27min
<span class="video-hd"><span class="superfluous"> - </span>
360p
</span></p></div><script>xv.thumbs.prepareVideo('1apas50f');</script></div>
</div>
<div class="pagination "><ul><li><a class="active" href="">1</a></li><li><a href="/search/hentai/1">2</a></li></ul></div>
<div id="footer"><div class="remove-ads">TrafficFactory footer</div></div>
</body></html>"##;

    const XNXX_TODAY_PAGE2_HTML: &str = r##"<div id="video_1j9cdy62" data-id="92814838" data-eid="1j9cdy62"  data-is-channel="1" class="thumb-block  with-uploader"><div class="thumb-inside"><div class="thumb"><a href="/video-1j9cdy62/60480478/THUMBNUM/her_big_butt_turned_me_on_i_was_masturbating_while_fantasizing_about_anal_sex."><img src="https://assets-cdn77.xnxx-cdn.com/img/lightbox/lightbox-blank.gif"
data-src="https://thumb-cdn77.xnxx-cdn.com/39b0660f-cfdd-473b-830d-61452f5a075d/8/xn_THUMBNUM_t.jpg"
data-videoid="92814838"
id="pic_92814838" /></a></div></div><div class="uploader"><a href="/porn-maker/sweetjuus2"><span class="name">Sweetjuus2</span></a></div><div class="thumb-under"><p><a href="/video-1j9cdy62/60480478/THUMBNUM/her_big_butt_turned_me_on_i_was_masturbating_while_fantasizing_about_anal_sex." title="Her big butt turned me on, I was masturbating while fantasizing about anal sex.">Her big butt turned me on</a></p><p class="metadata"><span class="right">
184 <span class="icon-f icf-eye"></span></span>
7min
<span class="video-hd"><span class="superfluous"> - </span>
1440p
</span></p></div><script>xv.thumbs.prepareVideo('1j9cdy62');</script></div>
<div id="video_1j93gd85" data-id="92803261" data-eid="1j93gd85"  data-is-channel="1" class="thumb-block  with-uploader"><div class="thumb-inside"><div class="thumb"><a href="/video-1j93gd85/60480478/0/busty_blonde_can_t_believe_how_big_he_is"><img src="https://assets-cdn77.xnxx-cdn.com/img/lightbox/lightbox-blank.gif"
data-src="https://thumb-cdn77.xnxx-cdn.com/e118ce4d-2903-41ed-ac98-491b6e5b6af8/8/xn_4_t.jpg"
data-videoid="92803261"
id="pic_92803261" /></a></div></div><div class="uploader"><a href="/porn-maker/ourdreamai"><span class="name">Ourdream</span></a></div><div class="thumb-under"><p><a href="/video-1j93gd85/60480478/0/busty_blonde_can_t_believe_how_big_he_is" title="Busty Blonde Can&#039;t Believe How BIG He Is">Busty Blonde</a></p><p class="metadata"><span class="right">
72.5k <span class="icon-f icf-eye"></span><span class="superfluous">98%</span></span>
8min
<span class="video-hd"><span class="superfluous"> - </span>
1080p
</span></p></div><script>xv.thumbs.prepareVideo('1j93gd85');</script></div>"##;

    const XNXX_BEST_HTML: &str = r##"<html><body>
<div class="pagination ">
<a class="can_hide" href="/best/2026-11/" data-page="0">1</a>
<a class="current" href="" data-page="1">2</a>
<a class="can_hide" href="/best/2026-11/2" data-page="2">3</a>
</div>
<div class="video-listing mozaique">
<div
	id="video-thumb-1j3kx7c2"
	class="thumb-block video"
	data-video='{"id":"1j3kx7c2","isChannel":true}'
><div class="thumb"><a class="thumb-link" href="/video-1j3kx7c2/alone_time_with_friends_mom" aria-label="Video"><picture><source
			data-srcset="https://thumb-cdn77.xnxx-cdn.com/a3774597-f355-4337-99fb-e7626e800d0c/6/xn_6_t.avif"
			type="image/avif"
					><img
		src="https://assets-cdn77.xnxx-cdn.com/v4/assets/common/img/blank.gif"		data-src="https://thumb-cdn77.xnxx-cdn.com/a3774597-f355-4337-99fb-e7626e800d0c/6/xn_6_t.jpg"		alt="Alone Time With Friends Mom"
											></picture></a><div class="thumb-overlay"><span class="top-right"></span></div></div><div class="thumb-under"><div class="uploader"><a class="name" href="/porn-maker/scott_stark">Scott Stark</a></div><a class="title" href="/video-1j3kx7c2/alone_time_with_friends_mom" title="Alone Time With Friends Mom">Alone Time With Friends Mom</a><div class="metadata"><span class="left">

					18min

											<span class="video-hd"><span class="superfluous"> - </span>
															1080p
													</span></span><span class="right">
											7.3M <span class="icon-f icf-eye"></span><span class="superfluous">100%</span></span></div></div></div>
</div>
<div class="pagination ">
<a class="current" href="" data-page="1">2</a>
</div>
<div id="footer"><footer>XNXX footer</footer></div>
</body></html>"##;

    const XNXX_CATEGORIES_HTML: &str = r##"<html><head><script>xv.conf={"sitename":"xnxx","dyn":{"main_cats":{"straight":{"id":"straight","url":"\/switch-sexual-orientation\/straight\/straight","name":"Straight"}},"categories":[{"label":"Transsexual","url":"\/trans","weight":93,"thumbs":[91926061],"nbvids":8000,"type":"cat","cat_id":36},{"label":"Black Hair","url":"\/search\/brunette","weight":95,"thumbs":[1,2],"nbvids":114214,"type":"cat","cat_id":25},{"label":"Milf","url":"\/search\/milf","weight":149,"nbvids":133277,"type":"cat","cat_id":19},{"label":"Family","url":"\/search\/familial_relations","weight":150,"nbvids":45174,"type":"cat","cat_id":79},{"label":"Hardcore","url":"\/search\/hardcore?top","weight":150,"nbvids":287370,"type":"search"}],"ads":{"categories":"","keywords":""}}};</script></head>
<body><ul id="side-cat-list" class="side-cat-list list-unstyled"></ul></body></html>"##;

    const XNXX_UPLOADER_JSON: &str = r##"{"main_cats":false,"type":"uploads","nb_videos":460,"nb_per_page":50,"current_page":0,"videos":[{"id":92817895,"eid":"1j9eqv0f","isfw":null,"u":"\/prof-video-click\/upload\/scott_stark\/olluvema9cc\/blonde_step_sister_sex_lessons","i":"https:\/\/thumb-cdn77.xnxx-cdn.com\/3a30cf78-77b5-4f82-9ed2-4bbdf0e75709\/8\/xn_26_t.jpg","tf":"Blonde Step Sister&#039;s Sex Lessons","t":"Blonde Step Sister...","d":"19min","r":"100%","n":"15.4k","p":"scott_stark","pn":"Scott Stark","pu":"\/porn-maker\/scott_stark","ch":true,"ut":"13 hours ago"}],"is_model":false,"is_channel":true,"result":true,"code":0}"##;

    #[test]
    fn test_video_id_is_canonical_and_valid() {
        assert_eq!(
            video_id("/video-1j9cdy62/60480478/THUMBNUM/her_big_butt.").as_deref(),
            Some("video-1j9cdy62/her_big_butt")
        );
        assert_eq!(
            video_id("/video-1j93gd85/60480478/0/busty_blonde").as_deref(),
            Some("video-1j93gd85/busty_blonde")
        );
        assert_eq!(
            video_id("/video-1apas50f/hentai").as_deref(),
            Some("video-1apas50f/hentai")
        );
        assert_eq!(
            video_id("video-1j20na8a/a..b c").as_deref(),
            Some("video-1j20na8a/a__b_c")
        );
        assert_eq!(video_id("/search/hentai"), None);
        assert_eq!(video_id("/video-1apas50f"), None);
        assert_eq!(video_id("/video-/x"), None);
    }

    #[test]
    fn test_parse_xnxx_get_dual_invariants() {
        let head = slice_xnxx_get_head(XNXX_GET_HTML).expect("head slice");
        let details = slice_xnxx_get_details(XNXX_GET_HTML).expect("details slice");
        assert!(head.contains("alone_time_with_friends_mom"));
        assert!(details.contains("abby rose"));
        assert!(
            !details.contains("var video_related") && !details.contains("TrafficFactory"),
            "Script and footer must be severed"
        );

        let res = parse_xnxx_get(XNXX_GET_HTML.as_bytes()).expect("XNXX get parse should succeed");
        assert_eq!(res.data.id, "video-1j3kx7c2/alone_time_with_friends_mom");
        assert!(crate::util::is_valid_id(&res.data.id));
        assert_eq!(res.data.title, "Alone Time With Friends Mom");
        assert_eq!(res.data.duration.as_deref(), Some("18min, 0sec"));
        assert_eq!(res.data.views.as_deref(), Some("7,312,845"));
        assert_eq!(res.data.rating.as_deref(), Some("97.06%"));
        assert_eq!(res.data.uploaded.as_deref(), Some("2026-11-02"));
        assert_eq!(res.data.upvoted.as_deref(), Some("67"));
        assert_eq!(res.data.downvoted.as_deref(), Some("45"));
        assert_eq!(res.data.tags, vec!["cumshot", "household fantasy"]);
        assert_eq!(res.data.models, vec!["abby rose", "scott stark"]);
        let uploader = res.data.uploader.as_ref().expect("uploader");
        assert_eq!(uploader.name, "Scott Stark");
        assert_eq!(uploader.id, "porn-maker/scott_stark");
        assert!(is_valid_path_id(&uploader.id, &[ACCOUNT_KIND]));
        assert_no_none(&serde_json::to_value(&res).unwrap());
        assert_eq!(res.assets[0], "https://www.xnxx.com/embedframe/ueitkthc9d5");
        assert_eq!(
            res.assets.last().map(String::as_str),
            Some(
                "https://hls-cdn77.xnxx-cdn.com/3f12ce2c-a241-49bc-ab21-d3be18fda471/0/hls.m3u8?secure=abc==,1796514126"
            )
        );
    }

    #[test]
    fn test_parse_xnxx_get_profile_upload_shows_views_and_no_account() {
        let html = XNXX_GET_HTML
            .replace(
                &XNXX_GET_HTML[XNXX_GET_HTML.find("<span class=\"metadata\">").unwrap()
                    ..XNXX_GET_HTML.find("</span>\n</div>\n</div>").unwrap() + 7],
                XNXX_GET_PROFILE_METADATA,
            )
            .replace("userInteractionCount", "removed");
        let res = parse_xnxx_get(html.as_bytes()).expect("get");
        assert_eq!(res.data.views.as_deref(), Some("130,287,744"));
        assert!(res.data.uploader.is_none());
        assert_no_none(&serde_json::to_value(&res).unwrap());
    }

    #[test]
    fn test_parse_xnxx_get_without_votes_or_views() {
        let bare = XNXX_GET_HTML
            .replace("rating-box", "removed")
            .replace("userInteractionCount", "removed")
            .replace("vote-actions", "removed");
        let res = parse_xnxx_get(bare.as_bytes()).expect("get");
        assert!(res.data.rating.is_none());
        assert!(res.data.views.is_none());
        assert!(res.data.upvoted.is_none());
        assert_no_none(&serde_json::to_value(&res).unwrap());
    }

    #[test]
    fn test_parse_xnxx_get_without_og_tags_is_an_error() {
        let html = "<html><head><title>x</title></head><body><span class=\"metadata\">7min</span></body></html>";
        assert!(matches!(
            parse_xnxx_get(html.as_bytes()),
            Err(AppError::Scraper(_))
        ));
    }

    #[test]
    fn test_parse_xnxx_search_and_fallback() {
        let url = "https://www.xnxx.com/search/hentai";
        let pruned = slice_xnxx_search(XNXX_SEARCH_HTML);
        assert!(!pruned.contains("TrafficFactory footer"));

        let res = parse_xnxx_list(XNXX_SEARCH_HTML.as_bytes(), url, 1).expect("search");
        assert_list_items(&res);
        assert_eq!(res.data.len(), 1);
        let item = &res.data[0];
        assert_eq!(item.id, "video-1apas50f/hentai");
        assert_eq!(item.title.as_deref(), Some("Hentai"));
        assert_eq!(item.duration.as_deref(), Some("27min"));
        assert_eq!(item.views.as_deref(), Some("4.4M"));
        assert_eq!(item.rating.as_deref(), Some("100%"));
        assert_eq!(
            item.video.as_deref(),
            Some("https://www.xnxx.com/embedframe/78442709")
        );

        let premature = format!(
            "<div class=\"mozaique cust-nb-cols\"><div class=\"pagination\">top</div></div>\n{XNXX_SEARCH_HTML}"
        );
        assert!(!slice_xnxx_search(&premature).contains("video_1apas50f"));
        let recovered = parse_xnxx_list(premature.as_bytes(), url, 1)
            .expect("Adaptive fallback must recover items after premature pagination");
        assert_eq!(recovered.data.len(), 1);
    }

    #[test]
    fn test_parse_xnxx_todays_selection_fragment() {
        let url = "https://www.xnxx.com/todays-selection/1";
        let res = parse_xnxx_list(XNXX_TODAY_PAGE2_HTML.as_bytes(), url, 2).expect("today");
        assert_list_items(&res);
        assert_eq!(res.data.len(), 2);
        assert_eq!(
            res.data[0].id,
            "video-1j9cdy62/her_big_butt_turned_me_on_i_was_masturbating_while_fantasizing_about_anal_sex"
        );
        assert_eq!(
            res.data[0].image.as_deref(),
            Some(
                "https://thumb-cdn77.xnxx-cdn.com/39b0660f-cfdd-473b-830d-61452f5a075d/8/xn_1_t.jpg"
            )
        );
        assert_eq!(res.data[0].views.as_deref(), Some("184"));
        assert!(res.data[0].rating.is_none());
        assert_eq!(
            res.data[1].id,
            "video-1j93gd85/busty_blonde_can_t_believe_how_big_he_is"
        );
        assert_eq!(
            res.data[1].title.as_deref(),
            Some("Busty Blonde Can't Believe How BIG He Is")
        );
        assert_eq!(res.data[1].duration.as_deref(), Some("8min"));
        assert_eq!(res.data[1].rating.as_deref(), Some("98%"));
    }

    #[test]
    fn test_parse_xnxx_best_listing() {
        let url = "https://www.xnxx.com/best/2026-11/1";
        let res = parse_xnxx_list(XNXX_BEST_HTML.as_bytes(), url, 2).expect("best");
        assert_list_items(&res);
        assert_eq!(res.data.len(), 1);
        let item = &res.data[0];
        assert_eq!(item.id, "video-1j3kx7c2/alone_time_with_friends_mom");
        assert_eq!(item.title.as_deref(), Some("Alone Time With Friends Mom"));
        assert_eq!(
            item.image.as_deref(),
            Some(
                "https://thumb-cdn77.xnxx-cdn.com/a3774597-f355-4337-99fb-e7626e800d0c/6/xn_6_t.jpg"
            )
        );
        assert_eq!(item.duration.as_deref(), Some("18min"));
        assert_eq!(item.views.as_deref(), Some("7.3M"));
        assert_eq!(item.rating.as_deref(), Some("100%"));
        assert_eq!(
            item.video.as_deref(),
            Some("https://www.xnxx.com/embedframe/1j3kx7c2")
        );
    }

    #[test]
    fn test_parse_xnxx_list_past_end_200_clamped_to_last_page_is_empty() {
        assert!(
            parse_xnxx_list(XNXX_BEST_HTML.as_bytes(), "u", 9999)
                .expect("best")
                .data
                .is_empty()
        );
        assert!(
            parse_xnxx_list(XNXX_SEARCH_HTML.as_bytes(), "u", 112)
                .expect("search")
                .data
                .is_empty()
        );
        let html = "<html><body><div class=\"mozaique cust-nb-cols\"></div><div id=\"footer\"></div></body></html>";
        assert!(
            parse_xnxx_list(html.as_bytes(), "u", 1)
                .expect("empty page is ok")
                .data
                .is_empty()
        );
    }

    #[test]
    fn test_parse_xnxx_categories_in_menu_order() {
        let res = parse_xnxx_categories(XNXX_CATEGORIES_HTML.as_bytes(), "u").expect("cats");
        let pairs: Vec<(&str, &str)> = res
            .data
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("familial_relations", "Family"),
                ("milf", "Milf"),
                ("brunette", "Black Hair"),
            ]
        );
        assert!(res.data.iter().all(|c| crate::util::is_valid_id(&c.id)));
        assert!(parse_xnxx_categories(b"<html></html>", "u").is_err());
    }

    #[test]
    fn test_parse_xnxx_uploader_listing() {
        let res = parse_xnxx_uploader(XNXX_UPLOADER_JSON.as_bytes(), "u").expect("uploader");
        assert_list_items(&res);
        let item = &res.data[0];
        assert_eq!(item.id, "video-1j9eqv0f/blonde_step_sister_sex_lessons");
        assert_eq!(
            item.title.as_deref(),
            Some("Blonde Step Sister's Sex Lessons")
        );
        assert_eq!(item.duration.as_deref(), Some("19min"));
        assert_eq!(item.views.as_deref(), Some("15.4k"));
        assert_eq!(item.rating.as_deref(), Some("100%"));
        assert_eq!(
            item.video.as_deref(),
            Some("https://www.xnxx.com/embedframe/1j9eqv0f")
        );
    }

    #[test]
    fn test_parse_xnxx_uploader_past_end_and_malformed() {
        let past_end = br#"{"main_cats":false,"result":false,"code":404}"#;
        assert!(
            parse_xnxx_uploader(past_end, "u")
                .expect("past end")
                .data
                .is_empty()
        );
        assert!(parse_xnxx_uploader(b"<html>", "u").is_err());
        let json = br#"{"videos":[{"u":"/x"},{"eid":"","u":"/prof-video-click/upload/a/e/slug"},{"eid":"abc","u":"/prof-video-click/upload/a/e/slug","tf":"T","i":"https://i"}]}"#;
        let res = parse_xnxx_uploader(json, "u").expect("valid entries survive");
        assert_eq!(res.data.len(), 1);
        assert_eq!(res.data[0].id, "video-abc/slug");
    }

    #[test]
    fn test_parse_xnxx_related_json_array() {
        let res = parse_xnxx_related(
            XNXX_GET_HTML.as_bytes(),
            "https://www.xnxx.com/video-1j3kx7c2/alone_time_with_friends_mom",
        )
        .expect("XNXX related JSON parse should succeed");
        assert_list_items(&res);
        assert_eq!(res.data.len(), 1);
        assert_eq!(res.data[0].id, "video-18hhnjc0/running_away");
        assert_eq!(res.data[0].title.as_deref(), Some("Running away"));
        assert_eq!(res.data[0].views.as_deref(), Some("50.6k"));
        assert_eq!(res.data[0].rating.as_deref(), Some("100%"));
        assert_eq!(
            res.data[0].video.as_deref(),
            Some("https://www.xnxx.com/embedframe/74719135")
        );
    }
}
