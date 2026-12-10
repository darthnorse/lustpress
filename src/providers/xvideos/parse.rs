use super::{BASE_URL, build_xvideos_url};
use crate::error::AppError;
use crate::model::{
    CategoriesResponse, Category, SearchItem, SearchResponse, StringOrNum, Uploader, VideoDetails,
    VideoResponse,
};
use crate::providers::listing::{canonical_video_id, is_alnum_token};
use crate::util::{
    absent, capture_group, decode_entities, elem_first, iso_date, second_to_minute, select_all,
    select_first, slice_before_footer, slice_head_meta, slice_list_window, slice_tag_window,
    static_regex, static_selector, text_of,
};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use std::sync::LazyLock;

// Video pages link accounts as a bare `/name`; `/channels/name` serves any account's listing.
pub const ACCOUNT_KIND: &str = "channels";

static SEL_OG_URL: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:url']"));
static SEL_OG_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:title']"));
static SEL_OG_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:image']"));
static SEL_OG_DURATION: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:duration']"));
static SEL_VIEWS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div#v-views strong.mobile-hide"));
static SEL_RATING: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.rating-good-perc"));
static SEL_JSON_LD: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("script[type='application/ld+json']"));
static SEL_UPVOTE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.rating-good-nbr"));
static SEL_DOWNVOTE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.rating-bad-nbr"));
static SEL_TAGS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("a.is-keyword.btn.btn-default"));
static SEL_MODELS: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("li.model a"));
static SEL_MAIN_UPLOADER: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("li.main-uploader a"));
static SEL_NAME: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("span.name"));
static SEL_EMBED_INPUT: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("input#copy-video-embed"));

static SEL_SEARCH_BLOCK: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.mozaique.cust-nb-cols div.thumb"));
static SEL_SEARCH_THUMB_UNDER: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.thumb-under"));
static SEL_SEARCH_A: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("a"));
static SEL_SEARCH_IMG: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("img"));
static SEL_SEARCH_DURATION: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.duration"));
static SEL_CARD_V4: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.thumb-block.video"));
static SEL_CARD_V4_LINK: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("a.thumb-link"));
static SEL_CARD_V4_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.title"));
static SEL_CARD_V4_VIEWS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.views-count"));
static SEL_CATEGORY_LINK: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("ul#main-cats-sub-list a[href^='/c/']"));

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

#[derive(Debug, Deserialize)]
pub struct XvideosRelatedRaw {
    pub u: String,
    pub t: String,
    pub i: String,
    pub d: String,
    pub n: String,
    pub r: String,
    pub id: Option<StringOrNum>,
}

#[derive(Debug, Deserialize)]
struct XvideosAccountVideos {
    #[serde(default)]
    videos: Vec<XvideosAccountVideo>,
}

#[derive(Debug, Deserialize)]
struct XvideosAccountVideo {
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

fn slice_xvideos_get_head(html: &str) -> Option<&str> {
    slice_head_meta(html, &["property=\"og:", "application/ld+json"])
}

fn slice_xvideos_get_meta(html: &str) -> Option<&str> {
    slice_tag_window(
        html,
        &[
            "video-metadata",
            "video-tags-list",
            "li class=\"model\"",
            "id=\"v-views\"",
        ],
        &[
            "var video_related",
            "html5player.",
            "<div id=\"footer\"",
            "<footer",
        ],
    )
}

fn slice_xvideos_get_tabs(html: &str) -> Option<&str> {
    slice_tag_window(
        html,
        &[
            "id=\"video-tabs\"",
            "id=\"v-views\"",
            "class=\"rating-total-txt\"",
        ],
        &["<div id=\"footer\"", "id=\"footer\"", "<footer"],
    )
}

pub(crate) fn slice_xvideos_search(html: &str) -> &str {
    slice_list_window(
        html,
        &[
            "class=\"mozaique",
            "class=\"video-listing",
            "class=\"frame-block thumb-block",
        ],
        &["class=\"pagination", "<div id=\"footer\"", "<footer"],
    )
}

pub fn video_id(href: &str) -> Option<String> {
    canonical_video_id(href, |head| {
        head.strip_prefix("video.")
            .or_else(|| head.strip_prefix("video"))
            .is_some_and(is_alnum_token)
    })
}

fn model_name(link: ElementRef<'_>) -> Option<String> {
    elem_first(&link, &SEL_NAME)
        .and_then(text_of)
        .or_else(|| text_of(link))
}

fn extract_uploader(doc: &Html) -> Option<Uploader> {
    let link = select_first(doc, &SEL_MAIN_UPLOADER)?;
    let account = link
        .value()
        .attr("href")?
        .trim_matches('/')
        .rsplit('/')
        .next()?;
    if account.is_empty() {
        return None;
    }
    Some(Uploader {
        name: model_name(link).unwrap_or_else(|| account.to_string()),
        id: format!("{ACCOUNT_KIND}/{account}"),
    })
}

fn extract_xvideos_get(
    html_str: &str,
    head_doc: &Html,
    meta_doc: &Html,
    tabs_doc: &Html,
) -> Option<VideoResponse> {
    let link = select_first(head_doc, &SEL_OG_URL)
        .and_then(|el| el.value().attr("content"))
        .and_then(absent)?;

    let mut parts = link.split('/');
    let id = match (parts.nth(3), parts.next()) {
        (Some(p3), Some(p4)) => video_id(&format!("{p3}/{p4}"))?,
        _ => return None,
    };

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

    let tab_text = |sel: &Option<Selector>| select_first(tabs_doc, sel).and_then(text_of);

    let script_url = |re: &Option<Regex>| {
        capture_group(re, html_str, 1)
            .map(|s| s.trim_matches('\'').trim_matches('"'))
            .and_then(absent)
    };

    let embed = select_first(tabs_doc, &SEL_EMBED_INPUT)
        .and_then(|el| el.value().attr("value"))
        .and_then(|val| capture_group(&RE_IFRAME_SRC, val, 1))
        .and_then(absent);

    let tags: Vec<String> = [meta_doc, tabs_doc]
        .iter()
        .map(|doc| {
            select_all(doc, &SEL_TAGS)
                .filter_map(text_of)
                .collect::<Vec<_>>()
        })
        .find(|found| !found.is_empty())
        .unwrap_or_default();

    let models: Vec<String> = [meta_doc, tabs_doc]
        .iter()
        .map(|doc| {
            select_all(doc, &SEL_MODELS)
                .filter_map(model_name)
                .collect::<Vec<_>>()
        })
        .find(|found| !found.is_empty())
        .unwrap_or_default();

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
            views: tab_text(&SEL_VIEWS),
            rating: tab_text(&SEL_RATING),
            uploaded,
            upvoted: tab_text(&SEL_UPVOTE),
            downvoted: tab_text(&SEL_DOWNVOTE),
            channel: None,
            uploader: extract_uploader(meta_doc).or_else(|| extract_uploader(tabs_doc)),
            models,
            tags,
        },
        source: link,
        assets,
    })
}

pub fn parse_xvideos_get(body: &[u8]) -> Result<VideoResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);

    if let (Some(head_slice), Some(tabs_slice)) = (
        slice_xvideos_get_head(&html_str),
        slice_xvideos_get_tabs(&html_str),
    ) {
        let head_doc = Html::parse_document(head_slice);
        let tabs_doc = Html::parse_document(tabs_slice);
        let meta_doc = slice_xvideos_get_meta(&html_str).map(Html::parse_document);
        let res = extract_xvideos_get(
            &html_str,
            &head_doc,
            meta_doc.as_ref().unwrap_or(&tabs_doc),
            &tabs_doc,
        );
        drop(meta_doc);
        drop(tabs_doc);
        drop(head_doc);

        if let Some(res) = res {
            return Ok(res);
        }
    }

    let document = Html::parse_document(slice_before_footer(&html_str));
    extract_xvideos_get(&html_str, &document, &document, &document)
        .ok_or_else(|| AppError::Scraper("No video found".to_string()))
}

struct Card<'a> {
    href: &'a str,
    embed_id: Option<&'a str>,
    title: Option<String>,
    image: Option<String>,
    duration: Option<String>,
    views: Option<String>,
    rating: Option<String>,
}

impl Card<'_> {
    fn into_item(self) -> Option<SearchItem> {
        let id = video_id(self.href)?;
        Some(SearchItem {
            link: build_xvideos_url(&id),
            id,
            title: self.title,
            image: self.image,
            duration: self.duration,
            rating: self.rating,
            views: self.views,
            uploader: None,
            video: self.embed_id.map(|e| format!("{BASE_URL}/embedframe/{e}")),
        })
    }
}

fn card_image(card: &ElementRef<'_>) -> Option<String> {
    elem_first(card, &SEL_SEARCH_IMG)
        .and_then(|img| {
            img.value()
                .attr("data-src")
                .or_else(|| img.value().attr("src"))
        })
        .and_then(absent)
}

fn extract_xvideos_search_items(document: &Html) -> Vec<SearchItem> {
    let titles_durations: Vec<(Option<String>, Option<String>)> =
        select_all(document, &SEL_SEARCH_THUMB_UNDER)
            .map(|el| {
                let title = elem_first(&el, &SEL_SEARCH_A)
                    .and_then(|a| a.value().attr("title"))
                    .and_then(absent);
                let duration = elem_first(&el, &SEL_SEARCH_DURATION).and_then(text_of);
                (title, duration)
            })
            .collect();

    let mut items = Vec::new();

    for (i, el) in select_all(document, &SEL_SEARCH_BLOCK).enumerate() {
        let Some(href) = elem_first(&el, &SEL_SEARCH_A).and_then(|a| a.value().attr("href")) else {
            continue;
        };
        if href.contains("THUMBNUM") || !href.contains("/video") {
            continue;
        }

        let (title, duration) = titles_durations.get(i).cloned().unwrap_or_default();

        items.extend(
            Card {
                href,
                embed_id: elem_first(&el, &SEL_SEARCH_IMG)
                    .and_then(|img| img.value().attr("data-videoid")),
                title,
                image: card_image(&el),
                duration,
                views: None,
                rating: None,
            }
            .into_item(),
        );
    }

    for el in select_all(document, &SEL_CARD_V4) {
        let Some(href) = elem_first(&el, &SEL_CARD_V4_LINK).and_then(|a| a.value().attr("href"))
        else {
            continue;
        };
        items.extend(
            Card {
                href,
                embed_id: el
                    .value()
                    .attr("id")
                    .and_then(|id| id.strip_prefix("video-thumb-")),
                title: elem_first(&el, &SEL_CARD_V4_TITLE)
                    .and_then(|t| t.value().attr("title"))
                    .and_then(absent),
                image: card_image(&el),
                duration: elem_first(&el, &SEL_SEARCH_DURATION).and_then(text_of),
                views: elem_first(&el, &SEL_CARD_V4_VIEWS).and_then(text_of),
                rating: None,
            }
            .into_item(),
        );
    }

    items
}

fn shown_page(html: &str) -> Option<u32> {
    capture_group(&RE_CURRENT_PAGE, html, 1).and_then(|n| n.parse().ok())
}

pub fn parse_xvideos_list(body: &[u8], url: &str, page: u32) -> Result<SearchResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);
    let clamped_past_end = shown_page(&html_str).is_some_and(|shown| shown < page);

    let items = if clamped_past_end {
        Vec::new()
    } else {
        let sliced = slice_xvideos_search(&html_str);
        let mut items = {
            let document = Html::parse_document(sliced);
            extract_xvideos_search_items(&document)
        };
        if items.is_empty() && sliced.len() < html_str.len() {
            let full_doc = Html::parse_document(&html_str);
            items = extract_xvideos_search_items(&full_doc);
        }
        items
    };

    Ok(SearchResponse {
        success: true,
        data: items,
        source: url.to_string(),
    })
}

pub fn parse_xvideos_categories(body: &[u8], url: &str) -> Result<CategoriesResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);
    let window = slice_tag_window(&html_str, &["id=\"main-cats-sub-list\""], &["</ul>"])
        .ok_or_else(|| AppError::Scraper("No categories found".to_string()))?;

    let data: Vec<Category> = {
        let document = Html::parse_document(window);
        select_all(&document, &SEL_CATEGORY_LINK)
            .filter_map(|a| {
                let id = a.value().attr("href")?.strip_prefix("/c/")?;
                Some(Category {
                    id: absent(id)?,
                    name: text_of(a)?,
                })
            })
            .collect()
    };

    if data.is_empty() {
        return Err(AppError::Scraper("No categories found".to_string()));
    }

    Ok(CategoriesResponse {
        success: true,
        data,
        source: url.to_string(),
    })
}

pub fn parse_xvideos_uploader(body: &[u8], url: &str) -> Result<SearchResponse, AppError> {
    let listing: XvideosAccountVideos = serde_json::from_slice(body)
        .map_err(|e| AppError::Scraper(format!("Failed to parse uploader videos JSON: {e}")))?;

    let data = listing
        .videos
        .into_iter()
        .filter_map(|video| {
            if video.eid.is_empty() {
                return None;
            }
            let slug = video.u.rsplit('/').next().filter(|s| !s.is_empty())?;
            let id = video_id(&format!("video.{}/{slug}", video.eid))?;
            let title = absent(&decode_entities(&video.tf)).or_else(|| absent(&video.t));
            Some(SearchItem {
                link: build_xvideos_url(&id),
                id,
                title,
                image: absent(&video.i),
                duration: absent(&video.d),
                rating: absent(&video.r),
                views: absent(&video.n),
                uploader: None,
                video: Some(format!("{BASE_URL}/embedframe/{}", video.eid)),
            })
        })
        .collect();

    Ok(SearchResponse {
        success: true,
        data,
        source: url.to_string(),
    })
}

pub fn parse_xvideos_related(body: &[u8], url: &str) -> Result<SearchResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);

    let related_json = capture_group(&RE_VIDEO_RELATED, &html_str, 1)
        .ok_or_else(|| AppError::Scraper("No result found".to_string()))?;

    let raw_list: Vec<XvideosRelatedRaw> = serde_json::from_str(related_json)
        .map_err(|e| AppError::Scraper(format!("Failed to parse related videos JSON: {e}")))?;

    if raw_list.is_empty() {
        return Err(AppError::Scraper("No result found".to_string()));
    }

    let items: Vec<SearchItem> = raw_list
        .into_iter()
        .filter_map(|rel| {
            let id = video_id(&rel.u)?;

            Some(SearchItem {
                link: build_xvideos_url(&id),
                id,
                title: absent(&rel.t),
                image: absent(&rel.i),
                duration: absent(&rel.d),
                rating: absent(&rel.r),
                views: absent(&rel.n),
                uploader: None,
                video: rel.id.map(|id| format!("{BASE_URL}/embedframe/{id}")),
            })
        })
        .collect();

    Ok(SearchResponse {
        success: true,
        data: items,
        source: url.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::test_support::assert_no_none;

    #[test]
    fn test_xvideos_static_patterns_compile() {
        assert!(SEL_OG_URL.is_some());
        assert!(SEL_OG_TITLE.is_some());
        assert!(SEL_OG_IMAGE.is_some());
        assert!(SEL_OG_DURATION.is_some());
        assert!(SEL_VIEWS.is_some());
        assert!(SEL_RATING.is_some());
        assert!(SEL_JSON_LD.is_some());
        assert!(SEL_UPVOTE.is_some());
        assert!(SEL_DOWNVOTE.is_some());
        assert!(SEL_TAGS.is_some());
        assert!(SEL_MODELS.is_some());
        assert!(SEL_EMBED_INPUT.is_some());
        assert!(SEL_SEARCH_BLOCK.is_some());
        assert!(SEL_SEARCH_THUMB_UNDER.is_some());
        assert!(SEL_SEARCH_A.is_some());
        assert!(SEL_SEARCH_IMG.is_some());
        assert!(SEL_SEARCH_DURATION.is_some());
        assert!(RE_THUMB_SLIDE.is_some());
        assert!(RE_THUMB_169.is_some());
        assert!(RE_VIDEO_URL.is_some());
        assert!(RE_VIDEO_HLS.is_some());
        assert!(RE_VIDEO_RELATED.is_some());
        assert!(RE_IFRAME_SRC.is_some());
        assert!(SEL_MAIN_UPLOADER.is_some());
        assert!(SEL_NAME.is_some());
        assert!(SEL_CARD_V4.is_some());
        assert!(SEL_CARD_V4_LINK.is_some());
        assert!(SEL_CARD_V4_TITLE.is_some());
        assert!(SEL_CARD_V4_VIEWS.is_some());
        assert!(SEL_CATEGORY_LINK.is_some());
        assert!(RE_CURRENT_PAGE.is_some());
    }

    fn assert_list_items(res: &SearchResponse) {
        assert!(!res.data.is_empty());
        for item in &res.data {
            assert!(!item.id.starts_with('/'), "{}", item.id);
            assert!(crate::util::is_valid_id(&item.id));
            assert_eq!(build_xvideos_url(&item.id), item.link);
            assert!(item.title.as_deref().is_some_and(|t| !t.is_empty()));
            assert!(item.image.as_deref().is_some_and(|i| !i.is_empty()));
        }
        assert_no_none(&serde_json::to_value(res).unwrap());
    }

    const XVIDEOS_FRONT_HTML: &str = r##"<html><body>
<div class="pagination "><ul><li class="first-button"><a class="active">Newest</a></li><li><a href="/new/1">2</a></li></ul></div>
<div class="mozaique cust-nb-cols">
<div id="video_olpemcf136e" data-id="92727247" data-eid="olpemcf136e" data-is-channel="1" class="frame-block thumb-block  "><div class="thumb-inside"><div class="thumb"><a href="/video.olpemcf136e/60479290/0/a_taste_for_older_men"><img src="https://assets-cdn77.xvideos-cdn.com/img/lightbox/lightbox-blank.gif"
data-src="https://thumbs-gcore.xvideos-cdn.com/54087ede-95a6-4b6b-9568-af66da9dc849/6/xv_3_t.jpg"
data-videoid="92727247" id="pic_92727247"
/></a></div></div><div class="thumb-under"><p class="title"><a href="/video.olpemcf136e/60479290/0/a_taste_for_older_men" title="A Taste for Older Men: Layla Jenner Starts Sucking Her Stepdad&#039;s Cock">A Taste for Older Men <span class="duration">17 min</span></a></p><p class="metadata"><span class="bg"><span class="duration">17 min</span><span><a href="/teamskeet"><span class="name">Team Skeet</span></a></span></span></p></div></div>
<div id="video_ollifev67d0" data-id="1" class="frame-block thumb-block  "><div class="thumb-inside"><div class="thumb"><a href="/video.ollifev67d0/THUMBNUM/amateur_couple"><img data-src="https://thumb/x.jpg" data-videoid="1" /></a></div></div><div class="thumb-under"><p class="title"><a href="/video.ollifev67d0/THUMBNUM/amateur_couple" title="Amateur couple">Amateur couple</a></p></div></div>
</div>
<div class="pagination "><ul><li class="first-button"><a class="active">Newest</a></li><li><a href="/new/1">2</a></li></ul></div>
<div id="footer"><footer>Make money with XVIDEOS</footer></div>
</body></html>"##;

    const XVIDEOS_BEST_HTML: &str = r##"<html><body>
<div class="video-listing mozaique">
<div id="video-thumb-oluikab48f4" class="thumb-block video" data-video='{"id":"oluikab48f4","isChannel":true}'><div class="thumb"><a class="thumb-link" href="/video.oluikab48f4/sneaky_alone_time_with_friends_mom" aria-label="Video"><picture><source
			data-srcset="https://thumb-cdn77.xvideos-cdn.com/a3774597-f355-4337-99fb-e7626e800d0c/6/xv_6_t.avif"
			type="image/avif"
					><img
		src="https://assets-cdn77.xvideos-cdn.com/v4/assets/common/img/blank.gif"		data-src="https://thumb-cdn77.xvideos-cdn.com/a3774597-f355-4337-99fb-e7626e800d0c/6/xv_6_t.jpg"		alt="Sneaky Alone Time"
											></picture></a><div class="thumb-overlay"><span class="top-right"><span class="video-hd-mark">1080p</span></span></div></div><div class="thumb-under"><div class="title" title="Sneaky Alone Time With Friends Mom &ndash; Abby Rose"><a href="/video.oluikab48f4/sneaky_alone_time_with_friends_mom" target="_blank">Sneaky Alone Time With Friends Mom &ndash; Abby Rose</a></div><div class="video-metadata"><a class="name" href="/scott_stark">Scott Stark</a><span class="sep">-</span><span class="views-count">2.2M</span><span class="views-text">Views</span><span class="sep">-</span><span class="duration-container"><span class="duration">18 min</span></span></div></div></div>
</div>
<div class="pagination ">
<a class="current" href="" data-page="1">2</a>
<a class="can_hide" href="/best/2026-11/2" data-page="2">3</a>
</div>
<div id="footer"><footer>Make money with XVIDEOS</footer></div>
</body></html>"##;

    const XVIDEOS_CATEGORIES_HTML: &str = r##"<html><body>
<ul class="head__menu-line__main-menu"><li><a class="head__menu-line__main-menu__lvl1" href="/best"><span class="main-cats-title"> Best Videos </span></a></li><li class="with-sub-list"><span class="main-cats-title">Categories</span><ul class="sub-list" id="main-cats-sub-list"><li class="dyn"><a href="/lang">Porn in your language</a></li><li class="dyntop-cat top-cat-34"><a href="/c/AI-239">AI</a></li><li class="dyntop-cat top-cat-38"><a href="/c/Amateur-65">Amateur</a></li><li class="dyntop-cat top-cat-31"><a href="/c/Asian_Woman-32">Asian</a></li></ul></li></ul>
<div class="mozaique cust-nb-cols"></div>
</body></html>"##;

    const XVIDEOS_UPLOADER_JSON: &str = r##"{"main_cats":false,"type":"uploads","nb_videos":32059,"nb_per_page":36,"current_page":0,"videos":[{"id":92727247,"eid":"olpemcf136e","isfw":null,"u":"\/prof-video-click\/upload\/teamskeet\/olpemcf136e\/a_taste_for_older_men_layla_jenner","i":"https:\/\/thumbs-gcore.xvideos-cdn.com\/54087ede-95a6-4b6b-9568-af66da9dc849\/6\/xv_3_t.jpg","tf":"A Taste for Older Men: Layla Jenner Starts Sucking Her Stepdad&#039;s Cock","t":"A Taste for Older Men: Layla Jenner Starts Suck...","d":"17 min","r":"100%","n":"54.4k","pn":"Team Skeet","pu":"\/teamskeet","ch":true}],"is_model":false,"is_channel":true,"result":true,"code":0}"##;

    #[test]
    fn test_parse_xvideos_front_listing() {
        let res = parse_xvideos_list(XVIDEOS_FRONT_HTML.as_bytes(), "https://www.xvideos.com/", 1)
            .expect("front");
        assert_list_items(&res);
        assert_eq!(res.data.len(), 1, "THUMBNUM cards are skipped");
        assert_eq!(res.data[0].id, "video.olpemcf136e/a_taste_for_older_men");
        assert_eq!(
            res.data[0].title.as_deref(),
            Some("A Taste for Older Men: Layla Jenner Starts Sucking Her Stepdad's Cock")
        );
        assert_eq!(res.data[0].duration.as_deref(), Some("17 min"));
    }

    #[test]
    fn test_parse_xvideos_best_listing() {
        let url = "https://www.xvideos.com/best/2026-11/1";
        let res = parse_xvideos_list(XVIDEOS_BEST_HTML.as_bytes(), url, 2).expect("best");
        assert_list_items(&res);
        let item = &res.data[0];
        assert_eq!(
            item.id,
            "video.oluikab48f4/sneaky_alone_time_with_friends_mom"
        );
        assert_eq!(
            item.title.as_deref(),
            Some("Sneaky Alone Time With Friends Mom \u{2013} Abby Rose")
        );
        assert_eq!(
            item.image.as_deref(),
            Some(
                "https://thumb-cdn77.xvideos-cdn.com/a3774597-f355-4337-99fb-e7626e800d0c/6/xv_6_t.jpg"
            )
        );
        assert_eq!(item.duration.as_deref(), Some("18 min"));
        assert_eq!(item.views.as_deref(), Some("2.2M"));
        assert_eq!(
            item.video.as_deref(),
            Some("https://www.xvideos.com/embedframe/oluikab48f4")
        );
    }

    #[test]
    fn test_parse_xvideos_list_past_end_200_clamped_to_last_page_is_empty() {
        let best = parse_xvideos_list(XVIDEOS_BEST_HTML.as_bytes(), "u", 9999).expect("best");
        assert!(best.data.is_empty());

        let clamped = XVIDEOS_SEARCH_HTML.replace(
            "<div id=\"footer\">",
            "<div class=\"pagination \"><ul><li><a class=\"active\" href=\"\">149</a></li></ul></div><div id=\"footer\">",
        );
        assert!(
            parse_xvideos_list(clamped.as_bytes(), "u", 10000)
                .expect("clamped")
                .data
                .is_empty()
        );
        assert_eq!(
            parse_xvideos_list(clamped.as_bytes(), "u", 149)
                .expect("last page")
                .data
                .len(),
            1
        );
    }

    #[test]
    fn test_parse_xvideos_list_past_end_200_without_cards_is_empty() {
        let html = "<html><body><div class=\"mozaique cust-nb-cols\"></div><div id=\"footer\"></div></body></html>";
        assert!(
            parse_xvideos_list(html.as_bytes(), "u", 9999)
                .expect("empty page is ok")
                .data
                .is_empty()
        );
    }

    #[test]
    fn test_parse_xvideos_categories() {
        let res = parse_xvideos_categories(XVIDEOS_CATEGORIES_HTML.as_bytes(), "u").expect("cats");
        let pairs: Vec<(&str, &str)> = res
            .data
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("AI-239", "AI"),
                ("Amateur-65", "Amateur"),
                ("Asian_Woman-32", "Asian")
            ]
        );
        assert!(res.data.iter().all(|c| crate::util::is_valid_id(&c.id)));
        assert!(parse_xvideos_categories(b"<html></html>", "u").is_err());
    }

    #[test]
    fn test_parse_xvideos_uploader_listing() {
        let res = parse_xvideos_uploader(XVIDEOS_UPLOADER_JSON.as_bytes(), "u").expect("uploader");
        assert_list_items(&res);
        let item = &res.data[0];
        assert_eq!(
            item.id,
            "video.olpemcf136e/a_taste_for_older_men_layla_jenner"
        );
        assert_eq!(
            item.title.as_deref(),
            Some("A Taste for Older Men: Layla Jenner Starts Sucking Her Stepdad's Cock")
        );
        assert_eq!(item.duration.as_deref(), Some("17 min"));
        assert_eq!(item.views.as_deref(), Some("54.4k"));
        assert_eq!(item.rating.as_deref(), Some("100%"));
        assert_eq!(
            item.video.as_deref(),
            Some("https://www.xvideos.com/embedframe/olpemcf136e")
        );
    }

    #[test]
    fn test_parse_xvideos_uploader_past_end_200_result_false_is_empty() {
        let past_end = br#"{"main_cats":false,"result":false,"code":404}"#;
        assert!(
            parse_xvideos_uploader(past_end, "u")
                .expect("past end")
                .data
                .is_empty()
        );
        assert!(parse_xvideos_uploader(b"<html>", "u").is_err());
    }

    #[test]
    fn test_parse_xvideos_get_without_og_tags_is_an_error() {
        let html = "<html><head><title>x</title></head><body><div id=\"v-views\"><strong class=\"mobile-hide\">1</strong></div></body></html>";
        assert!(matches!(
            parse_xvideos_get(html.as_bytes()),
            Err(AppError::Scraper(_))
        ));
    }

    #[test]
    fn test_parse_xvideos_uploader_skips_malformed_entries() {
        let json = br#"{"videos":[{"u":"/x"},{"eid":"","u":"/prof-video-click/upload/a/e/slug"},{"eid":"abc","u":"/prof-video-click/upload/a/abc/slug","tf":"T","i":"https://i"}]}"#;
        let res = parse_xvideos_uploader(json, "u").expect("valid entries survive");
        assert_eq!(res.data.len(), 1);
        assert_eq!(res.data[0].id, "video.abc/slug");
    }

    #[test]
    fn test_parse_xvideos_get_without_account_or_votes() {
        let bare = XVIDEOS_GET_HTML
            .replace("main-uploader", "removed")
            .replace("rating-good-perc", "removed")
            .replace("id=\"v-views\"", "id=\"removed\"");
        let res = parse_xvideos_get(bare.as_bytes()).expect("get");
        assert!(res.data.uploader.is_none());
        assert!(res.data.rating.is_none());
        assert!(res.data.views.is_none());
        assert_no_none(&serde_json::to_value(&res).unwrap());
    }

    const XVIDEOS_GET_HTML: &str = r##"<!DOCTYPE html>
<html>
<head>
    <meta property="og:title" content="Chizuru Mizuhara ntr cheating sex &vert; Anime hentai animation" />
    <meta property="og:url" content="https://www.xvideos.com/video.olpkhivb703/chizuru_mizuhara_ntr_cheating_sex_anime_hentai_animation" />
    <meta property="og:duration" content="192" />
    <meta property="og:image" content="https://thumb-cdn77.xvideos-cdn.com/99a9dc16-3e19-4c51-b5c4-2509755606aa/6/xv_19_t.jpg" />
    <script type="application/ld+json">
    {"@context":"https://schema.org","@type":"VideoObject","uploadDate":"2026-11-28T02:37:47+00:00"}
    </script>
</head>
<body>
    <div id="v-views"><strong class="mobile-hide">674,201</strong></div>
    <span class="rating-good-perc">82<span class="mobile-hide decimals">.0</span>%</span>
    <span class="rating-total-txt">1,171 votes</span>
    <span class="rating-good-nbr">959</span>
    <span class="rating-bad-nbr">212</span>
    <input id="copy-video-embed" type="text" readonly value="&lt;iframe src=&quot;https://www.xvideos.com/embedframe/olpkhivb703&quot;&gt;&lt;/iframe&gt;" />
    <a href="/tags/hentai" class="is-keyword btn btn-default">hentai</a>
    <a href="/tags/anime" class="is-keyword btn btn-default">anime</a>
    <div class="video-metadata video-tags-list"><ul>
    <li class="main-uploader"><a href="/teamskeet" class="btn btn-default label main uploader-tag hover-name"><span class="name"><span class="icon-f icf-device-tv-v2"></span> Team Skeet</span><span class="user-subscribe" data-user-profile="teamskeet"><span class="count">3M</span></span></a></li>
    <li class="model"><a href="/models/chizuru-hentai" class="btn btn-default label profile hover-name is-pornstar"><span class="name">Chizuru Mizuhara</span><span class="user-subscribe"><span class="count">113k</span></span></a></li>
    <li class="model"><a href="/pornstars/mike-mancini">Mike Mancini</a></li>
    </ul></div>
    <script>
        html5player.setVideoUrlHigh('https://mp4-gcore.xvideos-cdn.com/99a9dc16-3e19-4c51-b5c4-2509755606aa/6/mp4_sd.mp4?secure=6WbQKkPX7uzqatWeH2T43w==,1796514126');
        html5player.setVideoHLS('https://hls-cdn77.xvideos-cdn.com/99a9dc16-3e19-4c51-b5c4-2509755606aa/6/hls.m3u8?secure=abc==,1796514126');
        html5player.setThumbUrl169('https://thumb-cdn77.xvideos-cdn.com/99a9dc16-3e19-4c51-b5c4-2509755606aa/6/xv_19_p.avif');
        html5player.setThumbSlideBig('https://thumb-cdn77.xvideos-cdn.com/99a9dc16-3e19-4c51-b5c4-2509755606aa/6/mozaique_full.jpg');
        var video_related=[{"id":92746999,"u":"\/video.olmkufm929a\/monika_yandere_domination_anime_hentai_animation_doki_doki_literature_club_parody","i":"https:\/\/thumb-cdn77.xvideos-cdn.com\/06f9fb98-fdc6-43b1-9398-092554b3e4ff\/6\/xv_19_t.jpg","t":"Monika yandere domination","d":"5min","r":"91%","n":"120k"}];
    </script>
    <div id="footer"><footer><a href="https://info.xvideos.net/cpp">Make money with XVIDEOS</a></footer></div>
</body>
</html>"##;

    const XVIDEOS_SEARCH_HTML: &str = r##"<!DOCTYPE html>
<html><body>
<div class="mozaique cust-nb-cols">
    <div id="video_olpkhivb703" data-id="92680489" class="frame-block thumb-block">
        <div class="thumb-inside"><div class="thumb">
            <a href="/video.olpkhivb703/chizuru_mizuhara_ntr_cheating_sex_anime_hentai_animation">
                <img src="https://assets-cdn77.xvideos-cdn.com/img/lightbox/lightbox-blank.gif" data-src="https://thumb-cdn77.xvideos-cdn.com/99a9dc16-3e19-4c51-b5c4-2509755606aa/6/xv_19_t.jpg" data-videoid="92680489" />
            </a>
        </div></div>
        <div class="thumb-under">
            <p class="title"><a href="/video.olpkhivb703/chizuru_mizuhara_ntr_cheating_sex_anime_hentai_animation" title="Chizuru Mizuhara ntr cheating sex | Anime hentai animation">Chizuru Mizuhara</a></p>
            <span class="duration">3min</span>
        </div>
    </div>
</div>
<div id="footer"><footer><a href="https://info.xvideos.net/cpp">Make money with XVIDEOS</a></footer></div>
</body></html>"##;

    #[test]
    fn test_parse_xvideos_get_dual_invariants() {
        let head = slice_xvideos_get_head(XVIDEOS_GET_HTML).expect("head slice");
        let meta = slice_xvideos_get_meta(XVIDEOS_GET_HTML).expect("meta slice");
        let tabs = slice_xvideos_get_tabs(XVIDEOS_GET_HTML).expect("tabs slice");
        assert!(head.contains("video.olpkhivb703"));
        assert!(tabs.contains("674,201"));
        assert!(
            !meta.contains("var video_related") && !tabs.contains("Make money with XVIDEOS"),
            "Script and footer bloat must be severed"
        );

        let res = parse_xvideos_get(XVIDEOS_GET_HTML.as_bytes()).expect("XVideos get should pass");
        assert_eq!(
            res.data.id,
            "video.olpkhivb703/chizuru_mizuhara_ntr_cheating_sex_anime_hentai_animation"
        );
        assert_eq!(res.data.duration.as_deref(), Some("3min, 12sec"));
        assert_eq!(res.data.views.as_deref(), Some("674,201"));
        assert_eq!(res.data.upvoted.as_deref(), Some("959"));
        assert_eq!(res.data.downvoted.as_deref(), Some("212"));
        assert_eq!(res.data.tags, vec!["hentai", "anime"]);
        assert_eq!(res.data.models, vec!["Chizuru Mizuhara", "Mike Mancini"]);
        assert_eq!(res.data.rating.as_deref(), Some("82.0%"));
        assert_eq!(res.data.uploaded.as_deref(), Some("2026-11-28"));
        let uploader = res.data.uploader.as_ref().expect("uploader");
        assert_eq!(uploader.name, "Team Skeet");
        assert_eq!(uploader.id, "channels/teamskeet");
        assert_no_none(&serde_json::to_value(&res).unwrap());
        assert_eq!(
            res.assets[0],
            "https://www.xvideos.com/embedframe/olpkhivb703"
        );
        assert_eq!(
            res.assets.last().map(String::as_str),
            Some(
                "https://hls-cdn77.xvideos-cdn.com/99a9dc16-3e19-4c51-b5c4-2509755606aa/6/hls.m3u8?secure=abc==,1796514126"
            )
        );
    }

    #[test]
    fn test_parse_xvideos_search_related_and_fallback() {
        let url = "https://www.xvideos.com/?k=hentai";
        let with_chrome = XVIDEOS_SEARCH_HTML
            .replace("<body>", "<body><div class=\"pagination\">top</div>")
            .replace(
                "<div id=\"footer\">",
                "<div class=\"pagination\">bottom</div><div id=\"footer\">",
            );
        let pruned = slice_xvideos_search(&with_chrome);
        assert!(!pruned.contains("top</div>"));
        assert!(!pruned.contains("bottom</div>"));
        assert!(!pruned.contains("Make money with XVIDEOS"));

        let res =
            parse_xvideos_list(with_chrome.as_bytes(), url, 1).expect("XVideos search should pass");
        assert_eq!(res.data.len(), 1);
        assert_eq!(
            res.data[0].id,
            "video.olpkhivb703/chizuru_mizuhara_ntr_cheating_sex_anime_hentai_animation"
        );
        assert_eq!(
            res.data[0].video.as_deref(),
            Some("https://www.xvideos.com/embedframe/92680489")
        );

        let premature = format!(
            "<div class=\"mozaique cust-nb-cols\"><div class=\"pagination\">top</div></div>\n{XVIDEOS_SEARCH_HTML}"
        );
        assert!(!slice_xvideos_search(&premature).contains("video_olpkhivb703"));
        let recovered = parse_xvideos_list(premature.as_bytes(), url, 1)
            .expect("Adaptive fallback must recover cards after premature pagination");
        assert_eq!(recovered.data.len(), 1);

        let rel = parse_xvideos_related(
            XVIDEOS_GET_HTML.as_bytes(),
            "https://www.xvideos.com/video.olpkhivb703/chizuru_mizuhara",
        )
        .expect("XVideos related JSON should pass");
        assert_eq!(rel.data.len(), 1);
        assert_eq!(
            rel.data[0].id,
            "video.olmkufm929a/monika_yandere_domination_anime_hentai_animation_doki_doki_literature_club_parody"
        );
        assert_eq!(rel.data[0].link, build_xvideos_url(&rel.data[0].id));
        assert_eq!(rel.data[0].views.as_deref(), Some("120k"));
        assert_eq!(rel.data[0].rating.as_deref(), Some("91%"));
    }

    #[test]
    fn test_video_id_is_canonical_and_valid() {
        assert_eq!(
            video_id("/video.olhffcif519/she_had_nowhere_else_to_go_that_night..").as_deref(),
            Some("video.olhffcif519/she_had_nowhere_else_to_go_that_night")
        );
        assert_eq!(
            video_id("/video.olmedfice42/pov..._my_busty_bbw._the_hottest").as_deref(),
            Some("video.olmedfice42/pov____my_busty_bbw__the_hottest")
        );
        assert_eq!(
            video_id("/video.olmflub1db5/60480994/THUMBNUM/he_finished.").as_deref(),
            Some("video.olmflub1db5/he_finished")
        );
        assert_eq!(
            video_id("/video.olpemcf136e/60479290/0/a_taste").as_deref(),
            Some("video.olpemcf136e/a_taste")
        );
        assert_eq!(
            video_id("video12345/some_title").as_deref(),
            Some("video12345/some_title")
        );
        assert_eq!(video_id("/c/Amateur-65"), None);
        assert_eq!(video_id("/video.olhffcif519"), None);
        assert_eq!(video_id("/video./x"), None);
        for id in [
            "/video.olhffcif519/a..",
            "/video.olmedfice42/pov..._x._y",
            "/video.olmflub1db5/60480994/0/x.",
        ] {
            let id = video_id(id).unwrap();
            assert!(crate::util::is_valid_id(&id), "{id}");
            assert!(build_xvideos_url(&id).starts_with("https://www.xvideos.com/video"));
        }
    }

    #[test]
    fn test_dotted_slugs_become_valid_ids_in_list_related_and_uploader() {
        let list = r##"<div class="mozaique cust-nb-cols"><div id="video_olhffcif519" class="frame-block thumb-block"><div class="thumb"><a href="/video.olhffcif519/60480994/0/she_had_nowhere.."><img data-src="https://thumb/x.jpg" data-videoid="1" /></a></div><div class="thumb-under"><p class="title"><a href="/video.olhffcif519/60480994/0/she_had_nowhere.." title="She had nowhere">She had nowhere</a></p></div></div></div>"##;
        let res = parse_xvideos_list(list.as_bytes(), "u", 1).expect("list");
        assert_eq!(res.data[0].id, "video.olhffcif519/she_had_nowhere");
        assert_list_items(&res);

        let related = br##"<script>var video_related=[{"id":1,"u":"\/video.olmedfice42\/pov..._x._","i":"https:\/\/i","t":"T","d":"5min","r":"91%","n":"1k"},{"id":2,"u":"\/c\/nope","i":"https:\/\/i","t":"T","d":"5min","r":"91%","n":"1k"}];</script>"##;
        let res = parse_xvideos_related(related, "u").expect("related");
        assert_eq!(res.data.len(), 1);
        assert_eq!(res.data[0].id, "video.olmedfice42/pov____x__");
        assert_list_items(&res);

        let json = br#"{"videos":[{"eid":"abc","u":"/prof-video-click/upload/a/abc/slug...","tf":"T","i":"https://i"}]}"#;
        let res = parse_xvideos_uploader(json, "u").expect("uploader");
        assert_eq!(res.data[0].id, "video.abc/slug");
        assert_list_items(&res);
    }
}
