use super::{BASE_URL, KINDS, build_pornhub_url};
use crate::error::AppError;
use crate::model::{
    CategoriesResponse, Category, SearchItem, SearchResponse, Uploader, VideoDetails, VideoResponse,
};
use crate::providers::listing::{is_alnum_token, is_valid_path_id, parse_html_categories};
use crate::util::{
    absent, elem_first, find_earliest_tag_marker, find_first_prioritized_tag_marker, is_valid_id,
    iso_date, meta_content, second_to_minute, select_all, select_first, slice_head_meta,
    slice_list_window, slice_tag_window, static_selector, text_of,
};
use scraper::{ElementRef, Html, Selector};
use std::sync::LazyLock;

static SEL_CANONICAL: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("link[rel='canonical']"));
static SEL_OG_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:title']"));
static SEL_OG_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:image']"));
static SEL_OG_DURATION: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='video:duration']"));
static SEL_OG_VIDEO: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:video:url']"));
static SEL_JSON_LD: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("script[type='application/ld+json']"));
static SEL_VIEWS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.views > span.count"));
static SEL_RATING: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.ratingPercent > span.percent"));
static SEL_VIDEO_INFO: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.videoInfo"));
static SEL_UPVOTE: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("span.votesUp"));
static SEL_DOWNVOTE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.votesDown"));
static SEL_TAGS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.categoriesWrapper a.item, div.tagsWrapper a.item"));
static SEL_MODELS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.pornstarsWrapper.js-pornstarsWrapper a"));
static SEL_UPLOADER: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.userInfo div.usernameWrap a"));

static SEL_CARD: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("li.pcVideoListItem div.wrap"));
static SEL_CARD_LINK: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("a[href]"));
static SEL_CARD_TITLE: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("a[title]"));
static SEL_CARD_IMG: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("img"));
static SEL_CARD_DURATION: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("var.duration"));
static SEL_CARD_VIEWS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.views var"));

static SEL_CATEGORY: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("ul.categoriesListSection li.catPic"));
static SEL_CATEGORY_LINK: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.categoryTitleWrapper a"));
static SEL_CATEGORY_NAME: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("strong"));

const PH_GET_TAIL_MARKERS: &[&str] = &[
    "class=\"sideColumn\"",
    "recommendedVideos js-recommendedVideos",
    "class=\"recommendedVideos\"",
    "id=\"under-player-comments\"",
    "id=\"cmtWrapper\"",
    "<footer",
    "id=\"footer\"",
];

const PH_LIST_STARTS: &[&str] = &[
    "id=\"singleFeedSection\"",
    "id=\"videoCategory\"",
    "id=\"videoSearchResult\"",
    "id=\"mostRecentVideosSection\"",
    "id=\"showAllChanelVideos\"",
    "id=\"moreData\"",
];

const PH_LIST_ENDS: &[&str] = &[
    "class=\"sectionWrapper pornInLangWrapper",
    "class=\"sectionWrapper bottomSection",
    "id=\"moreDataBtn\"",
    "class=\"pagination3",
    "class=\"page_numbers\"",
    "class=\"pagination\"",
    "<footer",
    "id=\"footer\"",
];

const PH_FOOTER: &[&str] = &["<footer", "id=\"footer\""];

/// Rows outside the main grid that carry video cards of their own.
const PH_SECONDARY_SECTIONS: &[&str] =
    &["pornInLangWrapper", "bottomSection", "sideBarSubscriptions"];

pub const SEARCH_CATEGORY_PREFIX: &str = "search/";

/// Slices PornHub watch-page HTML before sidebars, recommendations, comments, and footer bloat.
pub(crate) fn slice_pornhub_get(html: &str) -> &str {
    let end_pos = find_earliest_tag_marker(html, 0, PH_GET_TAIL_MARKERS).unwrap_or(html.len());
    html.get(..end_pos).unwrap_or(html)
}

fn slice_pornhub_get_head(html: &str) -> Option<&str> {
    slice_head_meta(html, &["<link rel=\"canonical\"", "<meta property=\"og:"])
}

fn slice_pornhub_get_details(html: &str) -> Option<&str> {
    slice_tag_window(
        html,
        &["class=\"title-container\"", "<div class=\"views\""],
        PH_GET_TAIL_MARKERS,
    )
}

/// Slices a listing page to its main video grid, leaving out the header dropdowns,
/// "videos in your language", search bottom rows, pagination and footer.
pub(crate) fn slice_pornhub_list(html: &str) -> &str {
    slice_list_window(html, PH_LIST_STARTS, PH_LIST_ENDS)
}

pub(crate) fn slice_pornhub_related(html: &str) -> &str {
    let start = find_first_prioritized_tag_marker(
        html,
        0,
        &[
            "class=\"extraRelatedVid",
            "class=\"sideColumn\"",
            "recommendedVideos js-recommendedVideos",
            "class=\"recommendedVideos\"",
        ],
    )
    .unwrap_or(0);
    let end = find_earliest_tag_marker(
        html,
        start,
        &[
            "id=\"under-player-comments\"",
            "id=\"cmtWrapper\"",
            "<footer",
            "id=\"footer\"",
            "class=\"footer-wrap\"",
        ],
    )
    .unwrap_or(html.len());
    html.get(start..end).unwrap_or(html)
}

fn viewkey(href: &str) -> Option<&str> {
    let (_, rest) = href.split_once("viewkey=")?;
    let key = rest.split('&').next()?;
    is_alnum_token(key).then_some(key)
}

fn canonical_key(href: &str) -> Option<&str> {
    viewkey(href).or_else(|| href.rsplit('/').next().filter(|key| is_alnum_token(key)))
}

fn extract_upload_date(head_doc: &Html) -> Option<String> {
    select_all(head_doc, &SEL_JSON_LD).find_map(|script| {
        let text: String = script.text().collect();
        let pos = text.find("\"uploadDate\"")?;
        let raw = text.get(pos..)?.split('"').nth(3)?;
        absent(iso_date(raw))
    })
}

fn extract_uploader(doc: &Html) -> Option<Uploader> {
    let link = select_first(doc, &SEL_UPLOADER)?;
    let id = link.value().attr("href")?.trim_matches('/').to_string();
    if !is_valid_path_id(&id, KINDS) {
        return None;
    }
    Some(Uploader {
        name: text_of(link)?,
        id,
    })
}

fn extract_pornhub_get(head_doc: &Html, details_doc: &Html) -> Option<VideoResponse> {
    let id = select_first(head_doc, &SEL_CANONICAL)
        .and_then(|el| el.value().attr("href"))
        .and_then(canonical_key)?
        .to_string();
    let title = meta_content(head_doc, &SEL_OG_TITLE)?;
    let image = meta_content(head_doc, &SEL_OG_IMAGE);

    let duration = meta_content(head_doc, &SEL_OG_DURATION)
        .and_then(|v| v.parse::<u64>().ok())
        .map(second_to_minute);

    let uploaded = extract_upload_date(head_doc)
        .or_else(|| select_first(details_doc, &SEL_VIDEO_INFO).and_then(text_of));

    let vote = |sel: &Option<Selector>| {
        select_first(details_doc, sel)
            .and_then(|el| el.value().attr("data-rating"))
            .and_then(absent)
    };

    let assets: Vec<String> = [meta_content(head_doc, &SEL_OG_VIDEO), image.clone()]
        .into_iter()
        .flatten()
        .collect();

    Some(VideoResponse {
        success: true,
        data: VideoDetails {
            title,
            image,
            duration,
            views: select_first(details_doc, &SEL_VIEWS).and_then(text_of),
            rating: select_first(details_doc, &SEL_RATING).and_then(text_of),
            uploaded,
            upvoted: vote(&SEL_UPVOTE),
            downvoted: vote(&SEL_DOWNVOTE),
            channel: None,
            uploader: extract_uploader(details_doc),
            models: select_all(details_doc, &SEL_MODELS)
                .filter_map(text_of)
                .collect(),
            tags: select_all(details_doc, &SEL_TAGS)
                .filter_map(text_of)
                .collect(),
            id: id.clone(),
        },
        source: build_pornhub_url(&id),
        assets,
    })
}

pub fn parse_pornhub_get(body: &[u8]) -> Result<VideoResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);

    if let (Some(head_slice), Some(details_slice)) = (
        slice_pornhub_get_head(&html_str),
        slice_pornhub_get_details(&html_str),
    ) {
        let head_doc = Html::parse_document(head_slice);
        let details_doc = Html::parse_document(details_slice);
        let res = extract_pornhub_get(&head_doc, &details_doc);
        drop(head_doc);
        drop(details_doc);

        if let Some(res) = res {
            return Ok(res);
        }
    }

    let document = Html::parse_document(slice_pornhub_get(&html_str));
    extract_pornhub_get(&document, &document)
        .ok_or_else(|| AppError::Scraper("No video found".to_string()))
}

fn in_header_dropdown(card: ElementRef<'_>) -> bool {
    card.ancestors()
        .filter_map(ElementRef::wrap)
        .any(|el| el.value().classes().any(|c| c.starts_with("dropdown")))
}

fn in_secondary_section(card: ElementRef<'_>) -> bool {
    card.ancestors().filter_map(ElementRef::wrap).any(|el| {
        el.value()
            .classes()
            .any(|c| PH_SECONDARY_SECTIONS.contains(&c))
    })
}

fn card_image(card: &ElementRef<'_>) -> Option<String> {
    let img = elem_first(card, &SEL_CARD_IMG)?;
    ["src", "data-mediumthumb", "data-thumb_url", "data-src"]
        .into_iter()
        .filter_map(|attr| img.value().attr(attr))
        .find(|src| src.starts_with("http"))
        .and_then(absent)
}

fn extract_card(card: ElementRef<'_>) -> Option<SearchItem> {
    if in_header_dropdown(card) {
        return None;
    }
    let id = elem_first(&card, &SEL_CARD_LINK)
        .and_then(|a| a.value().attr("href"))
        .and_then(viewkey)?
        .to_string();

    Some(SearchItem {
        link: build_pornhub_url(&id),
        title: elem_first(&card, &SEL_CARD_TITLE)
            .and_then(|a| a.value().attr("title"))
            .and_then(absent),
        image: card_image(&card),
        duration: elem_first(&card, &SEL_CARD_DURATION).and_then(text_of),
        rating: None,
        views: elem_first(&card, &SEL_CARD_VIEWS).and_then(text_of),
        uploader: None,
        video: Some(format!("{BASE_URL}/embed/{id}")),
        id,
    })
}

fn extract_cards(html: &str, keep: fn(ElementRef<'_>) -> bool) -> Vec<SearchItem> {
    let document = Html::parse_document(html);
    select_all(&document, &SEL_CARD)
        .filter(|card| keep(*card))
        .filter_map(extract_card)
        .collect()
}

/// Re-reads the `wider` window when `sliced` had no cards and `wider` holds more.
fn extract_with_fallback<'a>(
    sliced: &str,
    wider: impl FnOnce() -> &'a str,
    keep: fn(ElementRef<'_>) -> bool,
) -> Vec<SearchItem> {
    let items = extract_cards(sliced, keep);
    if items.is_empty() {
        let wider = wider();
        if sliced.len() < wider.len() {
            return extract_cards(wider, keep);
        }
    }
    items
}

fn in_grid(card: ElementRef<'_>) -> bool {
    !in_secondary_section(card)
}

pub fn parse_pornhub_list(body: &[u8], url: &str) -> Result<SearchResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);
    let data = extract_with_fallback(
        slice_pornhub_list(&html_str),
        || slice_list_window(&html_str, PH_LIST_STARTS, PH_FOOTER),
        in_grid,
    );
    Ok(SearchResponse {
        success: true,
        data,
        source: url.to_string(),
    })
}

pub fn parse_pornhub_related(body: &[u8], url: &str) -> Result<SearchResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);
    let data = extract_with_fallback(slice_pornhub_related(&html_str), || &html_str, |_| true);
    if data.is_empty() {
        return Err(AppError::Scraper("No result found".to_string()));
    }
    Ok(SearchResponse {
        success: true,
        data,
        source: url.to_string(),
    })
}

fn category_id(item: &ElementRef<'_>, href: &str) -> Option<String> {
    let id = match href.strip_prefix("/video/search?search=") {
        Some(term) if !term.contains('_') => {
            format!("{SEARCH_CATEGORY_PREFIX}{}", term.replace('+', "_"))
        }
        Some(_) => return None,
        None => item.value().attr("data-category")?.trim().to_string(),
    };
    is_valid_id(&id).then_some(id)
}

fn extract_category(item: ElementRef<'_>) -> Option<Category> {
    let link = elem_first(&item, &SEL_CATEGORY_LINK)?;
    Some(Category {
        id: category_id(&item, link.value().attr("href")?)?,
        name: elem_first(&link, &SEL_CATEGORY_NAME).and_then(text_of)?,
    })
}

pub fn parse_pornhub_categories(body: &[u8], url: &str) -> Result<CategoriesResponse, AppError> {
    parse_html_categories(
        body,
        url,
        &["class=\"categoriesListSection"],
        PH_FOOTER,
        &SEL_CATEGORY,
        extract_category,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::listing::is_valid_path_id;
    use crate::providers::pornhub::{KINDS, build_pornhub_url};
    use crate::providers::test_support::assert_no_none;

    #[test]
    fn test_pornhub_static_selectors_compile() {
        assert!(SEL_CANONICAL.is_some());
        assert!(SEL_OG_TITLE.is_some());
        assert!(SEL_OG_IMAGE.is_some());
        assert!(SEL_OG_DURATION.is_some());
        assert!(SEL_OG_VIDEO.is_some());
        assert!(SEL_JSON_LD.is_some());
        assert!(SEL_VIEWS.is_some());
        assert!(SEL_RATING.is_some());
        assert!(SEL_VIDEO_INFO.is_some());
        assert!(SEL_UPVOTE.is_some());
        assert!(SEL_DOWNVOTE.is_some());
        assert!(SEL_TAGS.is_some());
        assert!(SEL_MODELS.is_some());
        assert!(SEL_UPLOADER.is_some());
        assert!(SEL_CARD.is_some());
        assert!(SEL_CARD_LINK.is_some());
        assert!(SEL_CARD_TITLE.is_some());
        assert!(SEL_CARD_IMG.is_some());
        assert!(SEL_CARD_DURATION.is_some());
        assert!(SEL_CARD_VIEWS.is_some());
        assert!(SEL_CATEGORY.is_some());
        assert!(SEL_CATEGORY_LINK.is_some());
        assert!(SEL_CATEGORY_NAME.is_some());
    }

    fn assert_list_items(res: &SearchResponse) {
        assert!(!res.data.is_empty());
        for item in &res.data {
            assert!(!item.id.starts_with('/'), "{}", item.id);
            assert!(crate::util::is_valid_id(&item.id), "{}", item.id);
            assert_eq!(build_pornhub_url(&item.id), item.link);
            assert!(item.title.as_deref().is_some_and(|t| !t.is_empty()));
            assert!(
                item.image
                    .as_deref()
                    .is_some_and(|i| i.starts_with("https://"))
            );
        }
        assert_no_none(&serde_json::to_value(res).unwrap());
    }

    fn ids(res: &SearchResponse) -> Vec<&str> {
        res.data.iter().map(|i| i.id.as_str()).collect()
    }

    const PH_GET_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
    <link rel="canonical" href="https://www.pornhub.com/view_video.php?viewkey=6afa6ad883ef7" />
    <meta property="og:title" content="I got &quot;fucked&quot; 6 times today!" />
    <meta property="og:image" content="https://pix-cdn77.phncdn.com/c6531/videos/202611/16/69358685/original_69358685.mov/plain/rs:fit:640:360/vts:435?hash=x&validto=1797008994" />
    <meta property="og:video:url" content="https://www.pornhub.com/embed/6afa6ad883ef7" />
    <meta property="video:duration" content="1362" />
    <script type="application/ld+json">
{
    "@context": "https://schema.org/",
    "@type": "VideoObject",
    "name": "I got fucked 6 times today!",
    "duration": "PT00H22M42S",
    "uploadDate": "2026-11-16T03:11:04+00:00",
    "author": {"@type": "Person", "name": "ItsPoppyPalmers", "url": "https://www.pornhub.com/model/itspoppypalmers"}
}
    </script>
</head>
<body>
<div class="title-container">
    <h1 class="title"><span class="inlineFree">I got fucked 6 times today!</span></h1>
</div>
<div class="ratingInfo">
    <div class="views"><span class="count">198K</span> Views</div>
    <div class="videoInfo">3 weeks ago</div>
</div>
<div class="ratingWrap"><span class="votesUp" data-rating="443">443</span></div>
<div class="video-detailed-info">
    <div class="video-info-row userRow">
        <div class="userInfoBlock">
            <div class="userAvatar"><a href="/model/itspoppypalmers" class="userAvatarLink"><img src="https://ei.phncdn.com/avatar.jpg" alt="avatar"></a></div>
            <div class="userInfo">
                <div class="usernameWrap clearfix" data-type="user" data-userid="3815838841">
                    <span class="usernameBadgesWrapper"><a rel="" href="/model/itspoppypalmers"  class="bolded">ItsPoppyPalmers</a><span class="verified-icon" data-title="Verified Model"></span></span>
                </div>
                <span>25 Videos</span>
            </div>
        </div>
        <div class="userActions">
            <a href="https://www.fanhub.com/@itspoppypalmers" class="externalLinkButton"><span class="content"><span class="text ">More of Me</span></span></a>
        </div>
    </div>
    <div class="video-info-row js-suggestionsRow isFirstRow">
        <div class="pornstarsWrapper js-pornstarsWrapper">
            <p>Pornstars&nbsp;</p>
            <a class="gtm-event-video-underplayer pstar-list-btn" data-label="pornstar" data-type="user" href="/model/poppy-palmers">
                <img loading="lazy" class="avatar" src="https://ei.phncdn.com/pstar.jpg" alt="avatar">
                Poppy Palmers <span class="psbox-link-container display-none"></span>
            </a>
            <div id="deletePornstarResult" class="suggest-result"></div>
        </div>
    </div>
    <div class="video-info-row js-suggestionsRow showLess">
        <div class="categoriesWrapper">
            <p>Categories&nbsp;</p>
            <a class="gtm-event-video-underplayer item" data-label="category" href="/categories/teen">18-25</a>
            <a class="gtm-event-video-underplayer item" data-label="category" href="/video?c=7">Big Dick</a>
        </div>
    </div>
    <div class="video-info-row showLess">
        <div class="tagsWrapper">
            <p>Tags</p>
            <a data-label="tag" class="gtm-event-video-underplayer item isTag" href="/video/search?search=free+use"><span>free use</span></a> <a data-label="tag" class="gtm-event-video-underplayer item isTag" href="/video/search?search=creampie"><span>creampie</span></a>
        </div>
    </div>
    <div class="video-info-row showLess moreActions"></div>
</div>
<div class="sideColumn"><div class="extraRelatedVid">Sidebar Card</div></div>
<div id="cmtWrapper" class="videoViewPage">
    <div class="cmtHeader"><h2>All Comments <span>(210)</span></h2></div>
</div>
<div id="footer">
    <div class="footerContent"><a href="https://www.pornhub.com/sitemap">Sitemap</a></div>
</div>
</body>
</html>"##;

    const PH_CHANNEL_USERNAME: &str = r##"<div class="usernameWrap clearfix" data-type="channel" data-channelid="45891">
                    <a href="/channels/vip-4k" data-label="channel" class="gtm-event-video-underplayer bolded">VIP 4K</a>
                </div>"##;

    const PH_PORNSTAR_USERNAME: &str = r##"<div class="usernameWrap clearfix" data-type="user" data-userid="617235451">
                    <span class="usernameBadgesWrapper"><a rel="" href="/pornstar/teddy-tarantino" class="bolded">Teddy Tarantino</a></span>
                </div>"##;

    fn with_username(block: &str) -> String {
        let start = PH_GET_HTML.find("<div class=\"usernameWrap").unwrap();
        let end = start + PH_GET_HTML[start..].find("</div>").unwrap() + "</div>".len();
        format!("{}{block}{}", &PH_GET_HTML[..start], &PH_GET_HTML[end..])
    }

    const PH_CARD_FRONT: &str = r##"<li class="pcVideoListItem js-pop videoblock " id="v495918325" data-video-vkey="6b146cf02e5ba">
 <div class="wrap flexibleHeight">
 <div class="phimage">
 <a href="/view_video.php?viewkey=6b146cf02e5ba" title="Stepsister Catches Stepbrother &amp; Shows Who’s the Boss" class="latestThumb fade videoPreviewBg linkVideoThumb js-linkVideoThumb img ">
 <img src="https://pix-cdn77.phncdn.com/c6531/videos/202612/05/71715435/original_71715435.mp4/plain/rs:fit:320:180/vts:551?hash=Z&validto=1797008551" alt="Stepsister" loading="lazy" class=" js-pop js-videoThumb thumb js-videoPreview" width="320" height="180" />
 <div class="marker-overlays js-noFade"><var class="bgShadeEffect duration tooltipTrig" data-title="Video Duration">22:54</var></div>
 </a>
 </div>
 <div class="thumbnail-info-wrapper clearfix">
 <div class="videoUploaderBlock">
 <div class="usernameWrapper"><div class="usernameWrap"><a rel="" href="/model/thea-rothwell" title="Thea Rothwell" class="">Thea Rothwell</a></div></div>
 <div class="videoDetailBlock"><span class="views"><i class="ph-icon-view-on tooltipTrig" data-title="Total Views"></i><var>387K</var></span><var class="added">4 days ago</var></div>
 </div>
 <div class="vidTitleWrapper"><span class="title"><a href="/view_video.php?viewkey=6b146cf02e5ba" title="Stepsister Catches Stepbrother &amp; Shows Who’s the Boss" class="thumbnailTitle ">Stepsister Catches Stepbrother</a></span></div>
 </div>
 </div>
</li>"##;

    const PH_CARD_LIST: &str = r##"<li class="pcVideoListItem js-pop videoblock videoBox  withKebabMenu" id="v496211935" data-video-vkey="6b1a2ac8d03b2">
 <div class="wrap flexibleHeight ">
 <div class="phimage">
 <a href="/view_video.php?viewkey=6b1a2ac8d03b2" title="Big butt lady has the sex" class=" fade fadeUp videoPreviewBg linkVideoThumb js-linkVideoThumb img">
 <img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" alt="Big butt lady has the sex" data-mediumthumb="https://pix-fl.phncdn.com/c6531/videos/202612/10/72249465/original_72249465.mp4/plain/rs:fit:320:180/vts:8.9?hdnea=st=1796922100~exp=1797008500" class="js-pop js-videoThumb thumb js-videoPreview" width="320" height="180" />
 <div class="marker-overlays js-noFade"><var class="duration">0:13</var></div>
 </a>
 </div>
 <div class="thumbnail-info-wrapper clearfix">
 <div class="thumbnail-info">
 <span class="title"><a href="/view_video.php?viewkey=6b1a2ac8d03b2" title="Big butt lady has the sex" class="gtm-event-thumb-click">Big butt lady has the sex</a></span>
 <div class="videoUploaderBlock clearfix"><div class="usernameWrap"><a rel="" href="/model/loosey_goosier" title="loosey_goosier" class="">loosey_goosier</a></div></div>
 <div class="videoDetailsBlock"><div><span class="views"><var>1.2K</var> views</span></div><var class="added">56 years ago</var></div>
 </div>
 </div>
 </div>
</li>
<li class="pcVideoListItem js-pop videoblock videoBox  withKebabMenu" id="v496097435" data-video-vkey="ph5f35b155286c1">
 <div class="wrap flexibleHeight ">
 <div class="phimage">
 <a href="/view_video.php?viewkey=ph5f35b155286c1&amp;pkey=1" title="VIP4K. Who&#039;s going to fuck this woman?" class=" fade fadeUp videoPreviewBg linkVideoThumb js-linkVideoThumb img">
 <img src="https://pix-fl.phncdn.com/c6541/videos/202612/08/72053015/original/01a25649.jpg/plain/rs:fit:320:180?hdnea=st=1796922127" alt="VIP4K" class="js-pop js-videoThumb thumb js-videoPreview" width="320" height="180" />
 <div class="marker-overlays js-noFade"><var class="duration">15:32</var></div>
 </a>
 </div>
 <div class="thumbnail-info-wrapper clearfix">
 <div class="thumbnail-info">
 <span class="title"><a href="/view_video.php?viewkey=ph5f35b155286c1" title="VIP4K. Who&#039;s going to fuck this woman?" class="gtm-event-thumb-click">VIP4K</a></span>
 <div class="videoDetailsBlock"><div><span class="views"><var>593</var> views</span></div><var class="added">56 years ago</var></div>
 </div>
 </div>
 </div>
</li>"##;

    const PH_CARD_ELSEWHERE: &str = r##"<li class="pcVideoListItem js-pop videoblock videoBox  " data-video-vkey="ffff0000aaaa1">
 <div class="wrap"><div class="phimage"><a href="/view_video.php?viewkey=ffff0000aaaa1" title="Not part of the listing"><img src="https://ei.phncdn.com/elsewhere.jpg" /><var class="duration">1:00</var></a></div></div>
</li>"##;

    fn page(list_open: &str, cards: &str, after_list: &str) -> String {
        format!(
            r##"<!DOCTYPE html><html><head><script>var head_bloat = 1;</script></head><body>
<ul class="dropdownHottestVideos videos" id="hottestMenuSection">{PH_CARD_ELSEWHERE}</ul>
<div class="sectionWrapper">
{list_open}
<li class="sniperModeEngaged"><div class="w91aiebj6w"><ins class="adsbytrafficjunky"></ins></div></li>
{cards}
</ul>
{after_list}
</div>
<div class="pagination3 paginationGated"><ul><li class="page_current"><span class="greyButton">1</span></li><li class="page_number"><a class="greyButton" href="?page=2">2</a></li></ul></div>
<div id="footer"><div class="footerContent"><a href="https://www.pornhub.com/sitemap">Sitemap</a></div></div>
</body></html>"##
        )
    }

    fn in_lang_section() -> String {
        format!(
            r##"<div class="sectionWrapper pornInLangWrapper videosInLang"><h2>Videos in English</h2><ul class="videos premiumStyle full-row-thumbs">{PH_CARD_ELSEWHERE}</ul></div>"##
        )
    }

    fn search_bottom_section() -> String {
        format!(
            r##"<div class="sectionWrapper bottomSection searchBottomSection"><ul class="videos search-video-thumbs clearfix" id="bottomVideos">{PH_CARD_ELSEWHERE}</ul></div>"##
        )
    }

    fn users_more_button() -> String {
        format!(
            r##"<button id="moreDataBtn" class="greyButton big light" type="button" onclick="loadMoreData('/users/nastyclub/videos/public/ajax?o=mr', '8', '1');">Load More</button>
<ul class="videos sidebar92pxThumbs sideBarSubscriptions clearfix" id="sideBarSubscriberSection">{PH_CARD_ELSEWHERE}</ul>"##
        )
    }

    const PH_CATEGORIES_HTML: &str = r##"<!DOCTYPE html><html><body>
<ul class="dropdownHottestVideos videos"><li class="catPic" data-category="999"><span class="categoryTitleWrapper"><a href="/video?c=999"><strong>Nav</strong></a></span></li></ul>
<div id="categoriesListingWrapper" class="categoriesSlidersWrapper">
<ul class="categoriesListSection">
<li class="catPic" data-category="17"><div class="category-wrapper"><div class="relativeWrapper phimage">
<a href="/video?c=17" alt="Ebony"><img src="https://ei.phncdn.com/static/images/categories/roku_17.jpg" alt="Ebony Porn Category" /></a>
<span class="categoryTitleWrapper"><a href="/video?c=17" class=""><strong>Ebony</strong><span class="videoCount"><var>51,357</var> Videos</span></a></span>
</div></div></li>
<li class="catPic" data-category="83"><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/transgender" class=""><strong>Transgender</strong></a></span></div></li>
<li class="catPic" data-category="37"><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/categories/teen" class=""><strong>18-25</strong></a></span></div></li>
</ul>
</div>
<div class="nf-videos"><h2 class="categoryHeading">All Porn Categories</h2>
<div id="categoriesListingWrapper" class="categoriesSlidersWrapper">
<ul class="categoriesListSection">
<li class="catPic" data-category="2421"><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/video/search?search=ai" class=""><strong>Ai</strong></a></span></div></li>
<li class="catPic" data-category="3"><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/video?c=3" class=""><strong>Amateur</strong></a></span></div></li>
<li class="catPic" data-category="17"><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/video?c=17" class=""><strong>Ebony</strong></a></span></div></li>
<li class="catPic" data-category="921"><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/video/search?search=big+reaction" class=""><strong>Big Reaction</strong></a></span></div></li>
<li class="catPic" data-category="931"><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/video/search?search=foo-bar" class=""><strong>Foo-Bar</strong></a></span></div></li>
<li class="catPic" data-category="932"><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/video/search?search=foo+bar" class=""><strong>Foo Bar</strong></a></span></div></li>
<li class="catPic" data-category="933"><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/video/search?search=foo_bar" class=""><strong>Foo_Bar</strong></a></span></div></li>
<li class="catPic" data-category=""><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/video?c=" class=""><strong>Broken</strong></a></span></div></li>
<li class="catPic" data-category="61"><div class="category-wrapper"><span class="categoryTitleWrapper"><a href="/video?c=61" class=""><strong> </strong></a></span></div></li>
</ul>
</div>
</div>
<div id="footer"><a href="https://www.pornhub.com/sitemap">Sitemap</a></div>
</body></html>"##;

    #[test]
    fn test_parse_pornhub_get_cleans_fields() {
        let head_slice = slice_pornhub_get_head(PH_GET_HTML).expect("head slice should match");
        let details_slice =
            slice_pornhub_get_details(PH_GET_HTML).expect("details slice should match");
        assert!(head_slice.contains("uploadDate"));
        assert!(details_slice.contains("Poppy Palmers"));
        assert!(!details_slice.contains("Sidebar Card"));
        assert!(!details_slice.contains("All Comments"));
        assert!(!details_slice.contains("Sitemap"));

        let res = parse_pornhub_get(PH_GET_HTML.as_bytes()).expect("PH get parse should succeed");
        assert_eq!(res.data.id, "6afa6ad883ef7");
        assert_eq!(res.data.title, "I got \"fucked\" 6 times today!");
        assert_eq!(res.data.duration.as_deref(), Some("22min, 42sec"));
        assert_eq!(res.data.views.as_deref(), Some("198K"));
        assert!(res.data.rating.is_none());
        assert_eq!(res.data.uploaded.as_deref(), Some("2026-11-16"));
        assert_eq!(res.data.upvoted.as_deref(), Some("443"));
        assert!(res.data.downvoted.is_none());
        assert_eq!(res.data.models, vec!["Poppy Palmers"]);
        assert_eq!(
            res.data.tags,
            vec!["18-25", "Big Dick", "free use", "creampie"]
        );
        let uploader = res.data.uploader.as_ref().expect("uploader");
        assert_eq!(uploader.name, "ItsPoppyPalmers");
        assert_eq!(uploader.id, "model/itspoppypalmers");
        assert!(is_valid_path_id(&uploader.id, KINDS));
        assert_eq!(res.source, build_pornhub_url("6afa6ad883ef7"));
        assert_eq!(res.assets[0], "https://www.pornhub.com/embed/6afa6ad883ef7");
        assert_no_none(&serde_json::to_value(&res).unwrap());
    }

    #[test]
    fn test_parse_pornhub_get_relative_date_and_rating_percent() {
        let html = PH_GET_HTML.replace("uploadDate", "removed").replace(
            "<span class=\"votesUp\" data-rating=\"443\">443</span>",
            "<span class=\"votesUp\" data-rating=\"443\">443</span><span class=\"votesDown\" data-rating=\"12\">12</span><div class=\"ratingPercent\"><span class=\"percent\">97%</span></div>",
        );
        let res = parse_pornhub_get(html.as_bytes()).expect("get");
        assert_eq!(res.data.uploaded.as_deref(), Some("3 weeks ago"));
        assert_eq!(res.data.rating.as_deref(), Some("97%"));
        assert_eq!(res.data.downvoted.as_deref(), Some("12"));
    }

    #[test]
    fn test_parse_pornhub_get_uploader_kinds() {
        let res = parse_pornhub_get(with_username(PH_CHANNEL_USERNAME).as_bytes()).expect("get");
        let uploader = res.data.uploader.expect("channel uploader");
        assert_eq!(uploader.name, "VIP 4K");
        assert_eq!(uploader.id, "channels/vip-4k");

        let users = PH_CHANNEL_USERNAME
            .replace("/channels/vip-4k", "/users/nastyclub")
            .replace("VIP 4K", "NastyClub");
        let res = parse_pornhub_get(with_username(&users).as_bytes()).expect("get");
        let uploader = res.data.uploader.expect("users uploader");
        assert_eq!(uploader.id, "users/nastyclub");
        assert!(is_valid_path_id(&uploader.id, KINDS));

        let res = parse_pornhub_get(with_username(PH_PORNSTAR_USERNAME).as_bytes()).expect("get");
        assert!(res.data.uploader.is_none());
    }

    #[test]
    fn test_parse_pornhub_get_with_sparse_details() {
        let html = with_username("")
            .replace("class=\"views\"", "class=\"removed\"")
            .replace("class=\"videoInfo\"", "class=\"removed\"")
            .replace("uploadDate", "removed")
            .replace("votesUp", "removed")
            .replace("video:duration", "removed")
            .replace("og:image", "removed")
            .replace("pornstarsWrapper", "removed");
        let res = parse_pornhub_get(html.as_bytes()).expect("get");
        assert!(res.data.uploader.is_none());
        assert!(res.data.views.is_none());
        assert!(res.data.uploaded.is_none());
        assert!(res.data.upvoted.is_none());
        assert!(res.data.duration.is_none());
        assert!(res.data.image.is_none());
        assert!(res.data.models.is_empty());
        assert_eq!(
            res.assets,
            vec!["https://www.pornhub.com/embed/6afa6ad883ef7"]
        );
        assert_no_none(&serde_json::to_value(&res).unwrap());
    }

    #[test]
    fn test_parse_pornhub_get_shorties_canonical() {
        let html = PH_GET_HTML.replace(
            "view_video.php?viewkey=6afa6ad883ef7\" />",
            "shorties/6afa6ad883ef7\" />",
        );
        assert!(html.contains("/shorties/6afa6ad883ef7"));
        let res = parse_pornhub_get(html.as_bytes()).expect("get");
        assert_eq!(res.data.id, "6afa6ad883ef7");
        assert_eq!(res.source, build_pornhub_url("6afa6ad883ef7"));
    }

    #[test]
    fn test_parse_pornhub_get_without_id_or_title_is_an_error() {
        let html = "<html><head><title>x</title></head><body><div class=\"views\"><span class=\"count\">1</span></div></body></html>";
        assert!(matches!(
            parse_pornhub_get(html.as_bytes()),
            Err(AppError::Scraper(_))
        ));
        let no_title = PH_GET_HTML.replace("og:title", "removed");
        assert!(parse_pornhub_get(no_title.as_bytes()).is_err());
    }

    #[test]
    fn test_parse_pornhub_front_page() {
        let html = page(
            r#"<ul class="full-row-thumbs display-grid col-3-sm col-4 videos" id="singleFeedSection">"#,
            PH_CARD_FRONT,
            "",
        );
        let pruned = slice_pornhub_list(&html);
        assert!(!pruned.contains("head_bloat"));
        assert!(!pruned.contains("ffff0000aaaa1"));
        assert!(!pruned.contains("Sitemap"));

        let res = parse_pornhub_list(html.as_bytes(), "u").expect("front");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["6b146cf02e5ba"]);
        let item = &res.data[0];
        assert_eq!(
            item.title.as_deref(),
            Some("Stepsister Catches Stepbrother & Shows Who’s the Boss")
        );
        assert_eq!(item.duration.as_deref(), Some("22:54"));
        assert_eq!(item.views.as_deref(), Some("387K"));
        assert_eq!(
            item.video.as_deref(),
            Some("https://www.pornhub.com/embed/6b146cf02e5ba")
        );
    }

    #[test]
    fn test_parse_pornhub_video_listing_skips_other_sections() {
        let html = page(
            r#"<ul id="videoCategory" class="nf-videos videos search-video-thumbs">"#,
            PH_CARD_LIST,
            &in_lang_section(),
        );
        let res = parse_pornhub_list(html.as_bytes(), "u").expect("newest");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["6b1a2ac8d03b2", "ph5f35b155286c1"]);
        let lazy = &res.data[0];
        assert_eq!(
            lazy.image.as_deref(),
            Some(
                "https://pix-fl.phncdn.com/c6531/videos/202612/10/72249465/original_72249465.mp4/plain/rs:fit:320:180/vts:8.9?hdnea=st=1796922100~exp=1797008500"
            )
        );
        assert_eq!(lazy.duration.as_deref(), Some("0:13"));
        assert_eq!(lazy.views.as_deref(), Some("1.2K"));
        assert_eq!(
            res.data[1].title.as_deref(),
            Some("VIP4K. Who's going to fuck this woman?")
        );
        assert_eq!(
            res.data[1].link,
            "https://www.pornhub.com/view_video.php?viewkey=ph5f35b155286c1"
        );
    }

    #[test]
    fn test_parse_pornhub_search_skips_header_and_bottom_videos() {
        let html = page(
            r#"<ul id="videoSearchResult" class="full-row-thumbs display-grid col-3-sm col-4 videos search-video-thumbs">"#,
            PH_CARD_LIST,
            &search_bottom_section(),
        );
        let res = parse_pornhub_list(html.as_bytes(), "u").expect("search");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["6b1a2ac8d03b2", "ph5f35b155286c1"]);
    }

    #[test]
    fn test_parse_pornhub_uploader_listings() {
        for (list_open, after_list) in [
            (
                r#"<ul class="full-row-thumbs videos row-5-thumbs newVerticalVideos"></ul><ul class="full-row-thumbs videos row-5-thumbs"  id="mostRecentVideosSection">"#,
                String::new(),
            ),
            (
                r#"<ul class="videos channelPornstars videosGridWrapper"></ul><ul class="videos row-5-thumbs videosGridWrapper" id="showAllChanelVideos">"#,
                String::new(),
            ),
            (
                r#"<ul id="moreData" class="videos row-3-thumbs gap-row-15">"#,
                users_more_button(),
            ),
        ] {
            let html = page(list_open, PH_CARD_LIST, &after_list);
            let res = parse_pornhub_list(html.as_bytes(), "u").expect("uploader");
            assert_list_items(&res);
            assert_eq!(
                ids(&res),
                vec!["6b1a2ac8d03b2", "ph5f35b155286c1"],
                "{list_open}"
            );
        }
    }

    #[test]
    fn test_parse_pornhub_list_without_cards_is_empty_and_falls_back() {
        let empty = page(r#"<ul id="videoCategory" class="videos">"#, "", "");
        assert!(
            parse_pornhub_list(empty.as_bytes(), "u")
                .expect("empty page is ok")
                .data
                .is_empty()
        );

        let premature = page(
            r#"<ul id="videoCategory" class="videos"><div class="pagination3">top</div>"#,
            PH_CARD_LIST,
            "",
        );
        assert!(!slice_pornhub_list(&premature).contains("6b1a2ac8d03b2"));
        let recovered = parse_pornhub_list(premature.as_bytes(), "u")
            .expect("Adaptive fallback must recover cards after a premature marker");
        assert!(ids(&recovered).contains(&"6b1a2ac8d03b2"));
    }

    #[test]
    fn test_parse_pornhub_profile_without_public_videos_ignores_playlists() {
        let html = format!(
            r##"<!DOCTYPE html><html><body>
<ul class="dropdownHottestVideos videos" id="hottestMenuSection">{PH_CARD_ELSEWHERE}</ul>
<section id="profileContent"><h2>Public Videos</h2><p>no videos</p>
<ul class="videos user-playlist"><li id="playlist_309627371" class="full-width"><div class="wrap" tabindex="0">
<div class="playAllLinkWrapper"><a class="playAllLink" href="/view_video.php?viewkey=ph6394ed3c67ce6&pkey=309627371" title="Play All"><img src="https://ei.phncdn.com/playlist.jpg" /></a></div>
</div></li></ul>
</section>
<div id="footer">Sitemap</div>
</body></html>"##
        );
        assert!(
            parse_pornhub_list(html.as_bytes(), "u")
                .expect("empty profile")
                .data
                .is_empty()
        );
    }

    #[test]
    fn test_parse_pornhub_categories_in_site_order() {
        let res = parse_pornhub_categories(PH_CATEGORIES_HTML.as_bytes(), "u").expect("cats");
        let pairs: Vec<(&str, &str)> = res
            .data
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("17", "Ebony"),
                ("83", "Transgender"),
                ("37", "18-25"),
                ("search/ai", "Ai"),
                ("3", "Amateur"),
                ("search/big_reaction", "Big Reaction"),
                ("search/foo-bar", "Foo-Bar"),
                ("search/foo_bar", "Foo Bar"),
            ]
        );
        assert!(res.data.iter().all(|c| crate::util::is_valid_id(&c.id)));
        assert_no_none(&serde_json::to_value(&res).unwrap());
        assert!(parse_pornhub_categories(b"<html></html>", "u").is_err());
    }

    #[test]
    fn test_pornhub_search_categories_round_trip_to_their_search() {
        use crate::providers::listing::WebSite;
        use crate::providers::pornhub::Site;

        let res = parse_pornhub_categories(PH_CATEGORIES_HTML.as_bytes(), "u").expect("cats");
        for (id, href) in [
            ("search/ai", "/video/search?search=ai"),
            ("search/big_reaction", "/video/search?search=big+reaction"),
            ("search/foo-bar", "/video/search?search=foo-bar"),
            ("search/foo_bar", "/video/search?search=foo+bar"),
        ] {
            assert!(res.data.iter().any(|c| c.id == id), "{id}");
            assert!(PH_CATEGORIES_HTML.contains(&format!("href=\"{href}\"")));
            assert_eq!(Site::category_url(id, 1), format!("{BASE_URL}{href}"));
        }
    }

    #[test]
    fn test_parse_pornhub_empty_grid_ignores_secondary_sections() {
        for after_list in [
            search_bottom_section(),
            in_lang_section(),
            users_more_button(),
        ] {
            let html = page(
                r#"<ul id="videoSearchResult" class="videos">"#,
                "",
                &after_list,
            );
            assert!(
                parse_pornhub_list(html.as_bytes(), "u")
                    .expect("empty grid")
                    .data
                    .is_empty(),
                "{after_list}"
            );
        }
    }

    #[test]
    fn test_parse_pornhub_related_with_comments_pagination() {
        let html = r##"<!DOCTYPE html>
<html><body>
    <ul class="dropdownHottestVideos">
        <li class="pcVideoListItem"><div class="wrap"><a href="/view_video.php?viewkey=nav000" title="Navbar Hottest"><img src="https://ei.phncdn.com/nav.jpg" /></a></div></li>
    </ul>
    <div id="cmtWrapper"><div class="pagination3"><li class="page_number">2</li></div></div>
    <div class="sideColumn">
        <div class="extraRelatedVid latestThumbDesign">
            <ul class="videos">
                <li class="pcVideoListItem videoblock">
                    <div class="wrap flexibleHeight">
                        <a href="/view_video.php?viewkey=65d3c46b9ab65" title="Sidebar Extra Related">
                            <img src="https://ei.phncdn.com/videos/side.jpg" />
                            <var class="duration">06:30</var>
                        </a>
                        <div class="videoDetailsBlock"><span class="views"><var>80K</var> views</span></div>
                    </div>
                </li>
            </ul>
        </div>
    </div>
    <div class="video-wrapper js-videosTabContent recommendedVideos js-recommendedVideos">
        <ul class="recommendedVideosListing">
            <li class="pcVideoListItem videoblock">
                <div class="wrap flexibleHeight">
                    <a href="javascript:void(0)" title="Ad"><img src="https://ei.phncdn.com/ad.jpg" /></a>
                </div>
            </li>
            <li class="pcVideoListItem videoblock">
                <div class="wrap flexibleHeight">
                    <a href="/view_video.php?viewkey=650474dde2a9d" title="Makima &amp; Power Cosplay Related">
                        <img src="https://ei.phncdn.com/videos/rel.jpg" />
                        <var class="duration">08:15</var>
                    </a>
                    <div class="videoDetailsBlock"><span class="views"><var>120K</var> views</span></div>
                </div>
            </li>
        </ul>
    </div>
    <div id="under-player-comments"><div id="cmtWrapper">Comments</div></div>
    <div id="footer"><a href="https://www.pornhub.com/sitemap">Sitemap</a></div>
</body></html>"##;
        let pruned = slice_pornhub_related(html);
        assert!(pruned.contains("65d3c46b9ab65"));
        assert!(pruned.contains("650474dde2a9d"));
        assert!(!pruned.contains("nav000"));
        assert!(!pruned.contains("page_number"));
        assert!(!pruned.contains("Comments"));
        assert!(!pruned.contains("Sitemap"));

        let res = parse_pornhub_related(html.as_bytes(), "u")
            .expect("Related parse must include sideColumn extraRelatedVid and recommendedVideos");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["65d3c46b9ab65", "650474dde2a9d"]);
        assert_eq!(
            res.data[1].title.as_deref(),
            Some("Makima & Power Cosplay Related")
        );
        assert!(parse_pornhub_related(b"<html><body></body></html>", "u").is_err());
    }
}
