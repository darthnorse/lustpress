use super::{BASE_URL, KINDS, build_youporn_url};
use crate::error::AppError;
use crate::model::{
    CategoriesResponse, Category, SearchItem, SearchResponse, Uploader, VideoDetails, VideoResponse,
};
use crate::providers::listing::{is_valid_path_id, parse_html_categories};
use crate::util::{
    absent, elem_all, elem_first, find_earliest_tag_marker, find_first_prioritized_tag_marker,
    is_valid_id, long_date, meta_content, second_to_minute, select_all, select_first,
    slice_before_footer, slice_head_meta, slice_tag_window, static_selector, text_of,
};
use scraper::{ElementRef, Html, Selector};
use std::collections::HashSet;
use std::sync::LazyLock;

static SEL_CANONICAL: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("link[rel='canonical']"));
static SEL_OG_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:title']"));
static SEL_OG_IMAGE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='og:image']"));
static SEL_OG_DURATION: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[property='video:duration']"));
static SEL_PUBLISH: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.publishedDate"));
static SEL_VIEWS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.tm_infoValue"));
static SEL_RATING: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.tm_rating_percent"));
static SEL_TAGS: LazyLock<Option<Selector>> = LazyLock::new(|| {
    static_selector(
        "div.videoTags a.bubble-porntag[href^='/category/'], div.videoTags a.bubble-porntag[href^='/porntags/']",
    )
});
static SEL_MODELS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("#metaDataPornstarInfo a.tm_pornstar_link span"));
static SEL_UPLOADER: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.submitByLink > a[href]"));

static SEL_CARD: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("article.video-box"));
static SEL_CARD_LINK: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("a.tm_video_link[href]"));
static SEL_CARD_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("a.tm_video_title span"));
static SEL_CARD_IMG: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("img.thumb-image"));
static SEL_CARD_DURATION: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector(".tm_video_duration"));
static SEL_CARD_STATS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector(".view-rating-container span.info-views"));

static SEL_CATEGORY: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div#categoryBoxWrapperAll a.categoryBox[href]"));
static SEL_CATEGORY_NAME: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("p.tm_category_title"));
static SEL_CATEGORY_IMG: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("img[alt]"));

const YP_LIST_STARTS: &[&str] = &["<article class=\"video-box"];

const YP_PAGINATION: &str = "id=\"pagination\"";

/// Carousels after the grid that carry video cards of their own.
const YP_SECONDARY_SECTIONS: &[&str] = &[
    "js_related_results_wrapper",
    "js_related_channels",
    "js_pornstar_search_results",
    "js_related_pornstars",
];

const YP_LIST_ENDS: &[&str] = &[
    YP_PAGINATION,
    "data-testid=\"related_channels_section\"",
    "class=\"js_related_channels",
    "class=\"js_pornstar_search_results",
    "class=\"js_related_pornstars",
    "id=\"categoryBoxWrapper\"",
    "class=\"related-searches",
    "id=\"wlCommentingSystemApp\"",
    "<footer",
    "id=\"footer\"",
];

const CATEGORY_PREFIX: &str = "/category/";

fn slice_youporn_get_head(html: &str) -> Option<&str> {
    slice_head_meta(
        html,
        &[
            "rel=\"canonical\"",
            "rel='canonical'",
            "property=\"og:",
            "property=\"video:duration\"",
        ],
    )
}

fn slice_youporn_get_details(html: &str) -> Option<&str> {
    slice_tag_window(
        html,
        &[
            "class=\"videoTags\"",
            "tm_rating_percent",
            "tm_infoValue",
            "submitByLink",
            "publishedDate",
            "metaDataPornstarInfo",
        ],
        &[
            "id=\"relatedVideosWrapper\"",
            "<article class=\"video-box",
            "id=\"wlCommentingSystemApp\"",
            "<footer",
            "id=\"footer\"",
        ],
    )
}

/// Where the listing parse starts and where its first video card is. When a carousel with
/// cards of its own opens before the first card, the parse starts at that carousel so its
/// cards can be told apart by ancestry.
fn listing_start(scope: &str) -> Option<(usize, usize)> {
    let card = find_first_prioritized_tag_marker(scope, 0, YP_LIST_STARTS)?;
    let from =
        find_earliest_tag_marker(scope.get(..card)?, 0, YP_SECONDARY_SECTIONS).unwrap_or(card);
    Some((from, card))
}

/// Slices a listing page from its first video card to the pagination, leaving out the
/// related channel, pornstar, category and search rows, comments and the footer.
pub(crate) fn slice_youporn_list(html: &str) -> &str {
    let scope = slice_before_footer(html);
    let Some((from, card)) = listing_start(scope) else {
        return scope;
    };
    let end = find_earliest_tag_marker(scope, card, YP_LIST_ENDS).unwrap_or(scope.len());
    scope.get(from..end).unwrap_or(scope)
}

/// The listing window when the pagination marker sits inside the first card (a placeholder
/// card carrying its own pagination): the end is searched again after that card closes.
/// Any other end marker stays a hard boundary.
fn slice_youporn_list_past_first_card(html: &str) -> Option<&str> {
    const CARD_END: &str = "</article>";
    let scope = slice_before_footer(html);
    let (from, card) = listing_start(scope)?;
    let first_card_end = card + scope.get(card..)?.find(CARD_END)? + CARD_END.len();
    let early_end = find_earliest_tag_marker(scope, card, YP_LIST_ENDS)?;
    if early_end >= first_card_end
        || find_earliest_tag_marker(scope, card, &[YP_PAGINATION]) != Some(early_end)
    {
        return None;
    }
    let end = find_earliest_tag_marker(scope, first_card_end, YP_LIST_ENDS).unwrap_or(scope.len());
    scope.get(from..end)
}

fn in_secondary_section(card: ElementRef<'_>) -> bool {
    card.ancestors().filter_map(ElementRef::wrap).any(|el| {
        el.value()
            .classes()
            .any(|c| YP_SECONDARY_SECTIONS.contains(&c))
    })
}

fn site_path(href: &str) -> &str {
    href.strip_prefix(BASE_URL).unwrap_or(href)
}

/// The numeric id of a `/watch/{id}/` or `/watch/{id}/{slug}/` link. Older videos carry a
/// `data-video-id` that differs from it, so the link is the only reliable source.
fn video_id(href: &str) -> Option<String> {
    let id = site_path(href).strip_prefix("/watch/")?.split('/').next()?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_string())
}

fn embed_url(id: &str) -> String {
    format!("{BASE_URL}/embed/{id}/")
}

fn extract_uploader(doc: &Html) -> Option<Uploader> {
    let link = select_first(doc, &SEL_UPLOADER)?;
    let id = site_path(link.value().attr("href")?).trim_matches('/');
    if !is_valid_path_id(id, KINDS) {
        return None;
    }
    Some(Uploader {
        name: text_of(link)?,
        id: id.to_string(),
    })
}

fn extract_models(doc: &Html) -> Vec<String> {
    let mut models: Vec<String> = Vec::new();
    for el in select_all(doc, &SEL_MODELS) {
        let Some(name) = absent(el.text().collect::<String>().trim().trim_end_matches(',')) else {
            continue;
        };
        if !models.contains(&name) {
            models.push(name);
        }
    }
    models
}

fn extract_youporn_get(head_doc: &Html, details_doc: &Html) -> Option<VideoResponse> {
    let id = select_first(head_doc, &SEL_CANONICAL)
        .and_then(|el| el.value().attr("href"))
        .and_then(video_id)?;
    let title = meta_content(head_doc, &SEL_OG_TITLE)?;
    let image = meta_content(head_doc, &SEL_OG_IMAGE);

    let duration = meta_content(head_doc, &SEL_OG_DURATION)
        .and_then(|v| v.parse::<u64>().ok())
        .map(second_to_minute);

    let uploaded = select_first(details_doc, &SEL_PUBLISH)
        .and_then(text_of)
        .and_then(|t| absent(t.trim_start_matches("Published on")))
        .map(|t| long_date(&t).unwrap_or(t));

    let rating = select_first(details_doc, &SEL_RATING)
        .and_then(text_of)
        .filter(|r| r.ends_with('%'));

    let tags = select_all(details_doc, &SEL_TAGS)
        .filter_map(text_of)
        .collect();

    let assets: Vec<String> = [Some(embed_url(&id)), image.clone()]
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
            rating,
            uploaded,
            upvoted: None,
            downvoted: None,
            channel: None,
            uploader: extract_uploader(details_doc),
            models: extract_models(details_doc),
            tags,
            id: id.clone(),
        },
        source: build_youporn_url(&id),
        assets,
    })
}

pub fn parse_youporn_get(body: &[u8]) -> Result<VideoResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);

    if let (Some(head_slice), Some(details_slice)) = (
        slice_youporn_get_head(&html_str),
        slice_youporn_get_details(&html_str),
    ) {
        let head_doc = Html::parse_document(head_slice);
        let details_doc = Html::parse_document(details_slice);
        let res = extract_youporn_get(&head_doc, &details_doc);
        drop(head_doc);
        drop(details_doc);

        if let Some(res) = res {
            return Ok(res);
        }
    }

    let document = Html::parse_document(slice_before_footer(&html_str));
    extract_youporn_get(&document, &document)
        .ok_or_else(|| AppError::Scraper("Video not found or inactive".to_string()))
}

fn card_image(card: &ElementRef<'_>) -> Option<String> {
    let img = elem_first(card, &SEL_CARD_IMG)?;
    ["data-src", "data-poster", "src"]
        .into_iter()
        .filter_map(|attr| img.value().attr(attr))
        .find(|src| src.starts_with("http"))
        .and_then(absent)
}

fn card_stats(card: &ElementRef<'_>) -> (Option<String>, Option<String>) {
    let (mut views, mut rating) = (None, None);
    for stat in elem_all(card, &SEL_CARD_STATS).filter_map(text_of) {
        let Some(value) = absent(
            stat.trim_start_matches("Views:")
                .trim_start_matches("Rating:"),
        ) else {
            continue;
        };
        if value.ends_with('%') {
            rating.get_or_insert(value);
        } else {
            views.get_or_insert(value);
        }
    }
    (views, rating)
}

fn extract_card(card: ElementRef<'_>) -> Option<SearchItem> {
    let id = elem_first(&card, &SEL_CARD_LINK)
        .and_then(|a| a.value().attr("href"))
        .and_then(video_id)?;

    let title = elem_first(&card, &SEL_CARD_TITLE)
        .and_then(text_of)
        .or_else(|| {
            elem_first(&card, &SEL_CARD_IMG)
                .and_then(|img| img.value().attr("alt"))
                .and_then(absent)
        });
    let (views, rating) = card_stats(&card);

    Some(SearchItem {
        link: build_youporn_url(&id),
        title,
        image: card_image(&card),
        duration: elem_first(&card, &SEL_CARD_DURATION).and_then(text_of),
        rating,
        views,
        uploader: None,
        video: Some(embed_url(&id)),
        id,
    })
}

fn extract_cards(html: &str) -> Vec<SearchItem> {
    let document = Html::parse_document(html);
    let mut seen = HashSet::new();
    select_all(&document, &SEL_CARD)
        .filter(|card| !in_secondary_section(*card))
        .filter_map(extract_card)
        .filter(|item| seen.insert(item.id.clone()))
        .collect()
}

fn extract_list(html_str: &str) -> Vec<SearchItem> {
    let sliced = slice_youporn_list(html_str);
    let items = extract_cards(sliced);
    if items.is_empty()
        && let Some(wider) = slice_youporn_list_past_first_card(html_str)
        && wider.len() > sliced.len()
    {
        return extract_cards(wider);
    }
    items
}

pub fn parse_youporn_list(body: &[u8], url: &str) -> Result<SearchResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);
    Ok(SearchResponse {
        success: true,
        data: extract_list(&html_str),
        source: url.to_string(),
    })
}

pub fn parse_youporn_related(body: &[u8], url: &str) -> Result<SearchResponse, AppError> {
    let res = parse_youporn_list(body, url)?;
    if res.data.is_empty() {
        return Err(AppError::Scraper("No result found".to_string()));
    }
    Ok(res)
}

fn category_name(link: &ElementRef<'_>) -> Option<String> {
    elem_first(link, &SEL_CATEGORY_NAME)
        .and_then(|p| {
            absent(
                &p.children()
                    .filter_map(|node| node.value().as_text().map(|t| t.to_string()))
                    .collect::<String>(),
            )
        })
        .or_else(|| {
            elem_first(link, &SEL_CATEGORY_IMG)
                .and_then(|img| img.value().attr("alt"))
                .and_then(absent)
        })
}

fn extract_category(link: ElementRef<'_>) -> Option<Category> {
    let id = link
        .value()
        .attr("href")?
        .strip_prefix(CATEGORY_PREFIX)?
        .trim_matches('/');
    if !is_valid_id(id) {
        return None;
    }
    Some(Category {
        id: id.to_string(),
        name: category_name(&link)?,
    })
}

pub fn parse_youporn_categories(body: &[u8], url: &str) -> Result<CategoriesResponse, AppError> {
    parse_html_categories(
        body,
        url,
        &["id=\"categoryBoxWrapperAll\""],
        &["class=\"countries-list", "<footer"],
        &SEL_CATEGORY,
        extract_category,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::listing::is_valid_path_id;
    use crate::providers::test_support::assert_no_none;
    use crate::providers::youporn::{KINDS, build_youporn_url};

    #[test]
    fn test_youporn_static_selectors_compile() {
        assert!(SEL_CANONICAL.is_some());
        assert!(SEL_OG_TITLE.is_some());
        assert!(SEL_OG_IMAGE.is_some());
        assert!(SEL_OG_DURATION.is_some());
        assert!(SEL_PUBLISH.is_some());
        assert!(SEL_VIEWS.is_some());
        assert!(SEL_RATING.is_some());
        assert!(SEL_TAGS.is_some());
        assert!(SEL_MODELS.is_some());
        assert!(SEL_UPLOADER.is_some());
        assert!(SEL_CARD.is_some());
        assert!(SEL_CARD_LINK.is_some());
        assert!(SEL_CARD_TITLE.is_some());
        assert!(SEL_CARD_IMG.is_some());
        assert!(SEL_CARD_DURATION.is_some());
        assert!(SEL_CARD_STATS.is_some());
        assert!(SEL_CATEGORY.is_some());
        assert!(SEL_CATEGORY_NAME.is_some());
        assert!(SEL_CATEGORY_IMG.is_some());
    }

    fn assert_list_items(res: &SearchResponse) {
        assert!(!res.data.is_empty());
        for item in &res.data {
            assert!(!item.id.starts_with('/'), "{}", item.id);
            assert!(crate::util::is_valid_id(&item.id), "{}", item.id);
            assert_eq!(build_youporn_url(&item.id), item.link);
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

    const YP_HEADER: &str = r##"<header>
<div class="list_el trendingSearch scrollButtons js_links_carousel_row">
    <ul id="trendingSearchesCnt" class="buttonsScrollableList">
        <li><a class="button bubble-button bubble-porntag" href="/porntags/lesbian-stepmom/">lesbian stepmom</a></li>
    </ul>
</div>
<div class="js_scrollableContent list-container"><a class="button bubble-porntag" href="/porntags/header-tag/">header tag</a></div>
</header>"##;

    const YP_GET_HTML: &str = r##"<!DOCTYPE html>
<html>
<head>
    <script>var head_bloat = 1;</script>
    <link rel="canonical" href="https://www.youporn.com/watch/189700021/" />
    <meta property="og:title" content="Behind the Scenes! Real life making Porn! &amp; Mom" />
    <meta property="og:image" content="https://fi1-ph.ypncdn.com/videos/202406/28/454465551/original/(m=eaSaaTbWx)(mh=fJnqx9ghxBCaiyT7)0.jpg" />
    <meta property="video:duration" content="2138" />
</head>
<body>
YP_HEADER
<div class="main_content tm_main_content" id="mainContent">
<div id="watch-container" class='container tm_container ' data-video-id="189700021">
<div class="videoTags" data-plw="plw_watch_page_tags">
    <div class="js_tags_carousel video-tags-carousel buttonsList">
        <div class="js_categoriesWrapper tm_categoriesWrapper list_el" data-testid="categories-pills-wrapper">
            <div class="js_scrollableContent list-container clearfix">
                <a class="button bubble-button bubble-porntag tm_carousel_tag" href="/pornstar/arty-cheys/">
                    Arty Cheys
                </a>
                <a class="button bubble-button bubble-porntag categories-tags tm_carousel_tag" href="/category/teens/">18-25</a>
                <a class="button bubble-button bubble-porntag categories-tags tm_carousel_tag" href="/category/anal/">Anal</a>
                <a class="button bubble-button bubble-porntag tm_carousel_tag" href="/porntags/huge-cock/">huge cock</a>
            </div>
        </div>
    </div>
</div>
<div class="watch-metadata">
    <h1 class="videoTitle tm_videoTitle">Behind the Scenes! Real life making Porn! &amp; Mom</h1>
    <div id="js_videoLikeDislikeWrapper" class="action-section tm_action-section" data-video-id="189700021">
        <div class="feature-action"><span class="tm_rating_percent" data-testid="video-rating-percent">82%</span></div>
        <div class="feature-action feature-actionViews">
            <i class="icon-pink-eye"></i> <span class="infoValue tm_infoValue" data-testid="video-view-count">385K</span> <span class="infoViews">Views</span>
        </div>
    </div>
    <div class="video-uploaderInfoWrapper" data-testid="watch-uploader-info">
        <div id="va-section">
            <div class="user-avatar-wrapper"><a href="/pornstar/oksana-katysheva/"><img class="userAvatar" alt="User Avatar" src="https://ei.phncdn.com/a.jpg"/></a></div>
            <div class="va-info-text">
                <div class="submitByLink">
                    <a href="/pornstar/oksana-katysheva/">Oksana Katysheva</a>
                    <span class="verified-wrapper"><i class="icon icon-verified-check" title="Verified Amateur Content"></i></span>
                </div>
                <div class="subscribersInfo">
                    <div class="publishedDate"><span class="publishedDate">Published on July 13, 2024</span></div>
                    <div class="video_views_info"><span>Featured 2 years ago</span></div>
                </div>
            </div>
        </div>
        <div class="suggest-pornstars-wrapper">
            <p>Pornstars:</p>
            <div id="metaDataPornstarInfo"><div class="pornstarsInfo"><div class="title-wrapper">
                <a href="/pornstar/arty-cheys/" class="metaDataPornstarLink tm_pornstar_link"><span>Arty Cheys, </span></a>
                <a href="/pornstar/nicole-murkovski/" class="metaDataPornstarLink tm_pornstar_link"><span>Nicole Murkovski, </span></a>
                <a href="/pornstar/oksana-katysheva/" class="metaDataPornstarLink tm_pornstar_link"><span>Oksana Katysheva</span></a>
            </div></div></div>
        </div>
    </div>
</div>
<div id="feature_tabs" class="feature-tabsWrapper">
    <div class="js_tab_link feature-tab featureRelated active" data-content-id="relatedVideosWrapper" data-testid="related-videos-tab">Related Videos</div>
</div>
<div data-testid="related-videos-section">
<div id="relatedVideosWrapper"  class="contentTab three-thumbs-row tm_relatedVideos">
RELATED_CARDS
</div>
</div>
<section id="wlCommentingSystemApp" class="wl_commenting_system_wrapper tm_commentingSystemApp">
    <h2 class="title-text">ALL COMMENTS</h2>
    COMMENT_CARD
</section>
</div>
</div>
<footer role="contentinfo"><ins class="adsbytrafficjunky">TrafficJunky Footer Ad</ins></footer>
</body>
</html>"##;

    const YP_CARD_PORNSTAR: &str = r##"<article class="video-box pc js_video-box js-pop"
             data-video-id="189700021"
             data-uploader-id="333081"
             data-uploader-type="pornstar"
             data-uploader-name="Oksana Katysheva"
             aria-label="Behind the Scenes! Real life making Porn! Mom Anal Training!"
             data-testid="video-box">
    <div class="preloadLine"></div>
    <a href="/watch/189700021/" data-testid="plw_video_thumbnail_link" class=" tm_video_link video-box-image js_video-box-url js-flipbookOn webm-videoPreview js-mediabook  gtm-event-thumb-click">
        <div class="thumb-image-container js_thumb-img-video">
            <img class="thumb-image js_lazy js-mediabook js-videoThumbWebm  js-videoPreview "
                data-src="https://fi1-ph.ypncdn.com/videos/202406/28/454465551/original/(m=eafT8f)(mh=TF51NCYCnmjr9n7L)0.jpg"
                src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAJCAQAAACRI2S5AAAAEElEQVR42mNkIAAYRxWAAQAG9gAKqv6+AwAAAABJRU5ErkJggg=="
                alt="Behind the Scenes! Real life making Porn! Mom Anal Training!"
                data-poster="https://fi1-ph.ypncdn.com/videos/202406/28/454465551/original/(m=eafT8f)(mh=TF51NCYCnmjr9n7L)0.jpg">
        </div>
        <div class="video-properties" aria-hidden="true">
            <div class="video-duration tm_video_duration">
                <span>

    35:38
</span>
            </div>
        </div>
    </a>
    <div class="thumb-info-wrapper">
        <div class="video-title-wrapper">
            <a href="/watch/189700021/" class="video-title-text tm_video_title gtm-event-thumb-click">
                <span>Behind the Scenes! Real life making Porn! Mom Anal Training!</span>
            </a>
        </div>
        <div class="info-views-container block">
            <div class="author-title-container"><a class="author-title-text " href="/pornstar/oksana-katysheva/">Oksana Katysheva</a></div>
            <div class="performers-list"><a  class="channel-performer" href="/pornstar/arty-cheys/">Arty Cheys</a></div>
        </div>
        <div class="info-views-container">
            <div class="view-rating-container">
                <i class="icon-pink-eye" aria-hidden="true"></i> <span class='info-views'><span class="sr-only">Views: </span>385K</span>
                <i class="icon-circle" aria-hidden="true"></i>
                <i class="icon-pink-thumb-up" aria-hidden="true"></i> <span class='info-views'><span class="sr-only">Rating: </span>82%</span>
            </div>
        </div>
    </div>
</article>"##;

    const YP_CARD_OLD: &str = r##"<article class="video-box pc js_video-box js-pop"
             data-video-id="49944721"
             data-uploader-type="amateur"
             data-uploader-name="cosmicbroccoli"
             data-testid="video-box">
    <a href="/watch/17110457/short-haired-enby-pegs-husband-11min-of-28/" data-testid="plw_video_thumbnail_link" class=" tm_video_link video-box-image js_video-box-url">
        <div class="thumb-image-container js_thumb-img-video">
            <img class="thumb-image js_lazy"
                data-src="https://fi1-ph.ypncdn.com/videos/202304/09/429186111/original/(m=eafT8f)(mh=Hd8fGWPGQuf2b2qe)4.jpg"
                src="data:image/png;base64,iVBORw0KGgo="
                alt="Short haired enby pegs husband &amp; more (11min of 28)">
        </div>
    </a>
    <div class="thumb-info-wrapper">
        <div class="info-views-container block">
            <div class="author-title-container"><a class="author-title-text " href="https://www.youporn.com/amateur/cosmicbroccoli/">cosmicbroccoli</a></div>
        </div>
        <div class="info-views-container">
            <div class="view-rating-container">
                <i class="icon-pink-thumb-up" aria-hidden="true"></i> <span class='info-views'><span class="sr-only">Rating: </span>98%</span>
                <i class="icon-pink-eye" aria-hidden="true"></i> <span class='info-views'><span class="sr-only">Views: </span>423K</span>
            </div>
        </div>
    </div>
</article>"##;

    const YP_AD: &str = r##"<div class="video-box pc wbmlziwgkjay"><ins class='adsbytrafficjunky' data-site-id='30'></ins></div>
<div class='e8-column'><div><ins class='adsbytrafficjunky' data-spot-id='2500812'></ins></div></div>"##;

    const YP_CARD_ELSEWHERE: &str = r##"<article class="video-box pc js_video-box js-pop" data-video-id="999000111">
    <a href="/watch/999000111/" class=" tm_video_link video-box-image"><img class="thumb-image" data-src="https://fi1-ph.ypncdn.com/elsewhere.jpg" alt="Not part of the listing"></a>
</article>"##;

    fn page(title: &str, cards: &str, after_list: &str) -> String {
        format!(
            r##"<!DOCTYPE html><html><head><script>var head_bloat = 1;</script></head><body>
{YP_HEADER}
<div class="main_content tm_main_content" id="mainContent">
<div class="title-bar"><h2 class="title-text">{title}</h2></div>
<div class="video_listing full-row-thumbs topRightPlace" data-testid="video_list">
{YP_AD}
{cards}
</div>
{after_list}
<nav data-testid="pagination_navigation" id="pagination" class="tm_w_pagination" aria-label="Pagination">
<a class="tm_pagination_link pagination_number_link" href="/?page=2">2</a>
</nav>
</div>
<footer role="contentinfo"><ins class="adsbytrafficjunky">TrafficJunky Footer Ad</ins></footer>
</body></html>"##
        )
    }

    fn get_html() -> String {
        YP_GET_HTML
            .replace("YP_HEADER", YP_HEADER)
            .replace(
                "RELATED_CARDS",
                &format!("{YP_CARD_PORNSTAR}{YP_AD}{YP_CARD_OLD}"),
            )
            .replace("COMMENT_CARD", YP_CARD_ELSEWHERE)
    }

    fn with_uploader(link: &str) -> String {
        get_html().replace(
            r#"<a href="/pornstar/oksana-katysheva/">Oksana Katysheva</a>"#,
            link,
        )
    }

    #[test]
    fn test_parse_youporn_get_cleans_fields() {
        let html = get_html();
        let res = parse_youporn_get(html.as_bytes()).expect("YouPorn get should pass");
        assert_eq!(res.data.id, "189700021");
        assert_eq!(
            res.data.title,
            "Behind the Scenes! Real life making Porn! & Mom"
        );
        assert_eq!(res.data.duration.as_deref(), Some("35min, 38sec"));
        assert_eq!(res.data.views.as_deref(), Some("385K"));
        assert_eq!(res.data.rating.as_deref(), Some("82%"));
        assert!(res.data.upvoted.is_none());
        assert!(res.data.downvoted.is_none());
        assert_eq!(res.data.uploaded.as_deref(), Some("2024-07-13"));
        assert_eq!(res.data.tags, vec!["18-25", "Anal", "huge cock"]);
        assert_eq!(
            res.data.models,
            vec!["Arty Cheys", "Nicole Murkovski", "Oksana Katysheva"]
        );
        let uploader = res.data.uploader.as_ref().expect("uploader");
        assert_eq!(uploader.name, "Oksana Katysheva");
        assert_eq!(uploader.id, "pornstar/oksana-katysheva");
        assert!(is_valid_path_id(&uploader.id, KINDS));
        assert_eq!(res.source, build_youporn_url("189700021"));
        assert_eq!(
            res.assets,
            vec![
                "https://www.youporn.com/embed/189700021/",
                "https://fi1-ph.ypncdn.com/videos/202406/28/454465551/original/(m=eaSaaTbWx)(mh=fJnqx9ghxBCaiyT7)0.jpg"
            ]
        );
        assert_no_none(&serde_json::to_value(&res).unwrap());
    }

    #[test]
    fn test_parse_youporn_get_slug_canonical_gives_numeric_id() {
        let html = get_html().replace(
            "https://www.youporn.com/watch/189700021/",
            "https://www.youporn.com/watch/17110457/short-haired-enby-pegs-husband/",
        );
        let res = parse_youporn_get(html.as_bytes()).expect("get");
        assert_eq!(res.data.id, "17110457");
        assert_eq!(res.source, build_youporn_url("17110457"));
    }

    #[test]
    fn test_parse_youporn_get_uploader_kinds() {
        for (link, name, id) in [
            (
                r#"<a href="/amateur/purepleasurex-ph/">Pure Pleasure</a>"#,
                "Pure Pleasure",
                "amateur/purepleasurex-ph",
            ),
            (
                r#"<a href="/channel/futanari/">Futanari</a>"#,
                "Futanari",
                "channel/futanari",
            ),
            (
                r#"<a href="https://www.youporn.com/amateur/cosmicbroccoli/">cosmicbroccoli</a>"#,
                "cosmicbroccoli",
                "amateur/cosmicbroccoli",
            ),
        ] {
            let res = parse_youporn_get(with_uploader(link).as_bytes()).expect("get");
            let uploader = res.data.uploader.expect(link);
            assert_eq!(uploader.name, name);
            assert_eq!(uploader.id, id);
            assert!(is_valid_path_id(&uploader.id, KINDS));
        }

        for link in [
            r#"<a href="/uservids/someone/">Someone</a>"#,
            r#"<a href="https://landing.example.com/">Join</a>"#,
            r#"<a href="/channel/futanari/"> </a>"#,
            "",
        ] {
            let res = parse_youporn_get(with_uploader(link).as_bytes()).expect("get");
            assert!(res.data.uploader.is_none(), "{link}");
        }
    }

    #[test]
    fn test_parse_youporn_get_with_sparse_details() {
        let html = with_uploader("")
            .replace("tm_infoValue", "removed")
            .replace("tm_rating_percent", "removed")
            .replace("class=\"publishedDate\"", "class=\"removed\"")
            .replace("video:duration", "removed")
            .replace("og:image", "removed")
            .replace("metaDataPornstarInfo", "removed")
            .replace("class=\"videoTags\"", "class=\"removed\"");
        let res = parse_youporn_get(html.as_bytes()).expect("get");
        assert!(res.data.uploader.is_none());
        assert!(res.data.views.is_none());
        assert!(res.data.rating.is_none());
        assert!(res.data.uploaded.is_none());
        assert!(res.data.duration.is_none());
        assert!(res.data.image.is_none());
        assert!(res.data.models.is_empty());
        assert!(res.data.tags.is_empty());
        assert_eq!(res.assets, vec!["https://www.youporn.com/embed/189700021/"]);
        assert_no_none(&serde_json::to_value(&res).unwrap());
    }

    #[test]
    fn test_parse_youporn_get_relative_date_stays() {
        let html = get_html().replace("Published on July 13, 2024", "Published on 3 weeks ago");
        let res = parse_youporn_get(html.as_bytes()).expect("get");
        assert_eq!(res.data.uploaded.as_deref(), Some("3 weeks ago"));
    }

    #[test]
    fn test_parse_youporn_get_without_video_is_an_error() {
        let removed = get_html().replace(
            "https://www.youporn.com/watch/189700021/",
            "https://www.youporn.com/video-removed/",
        );
        assert!(matches!(
            parse_youporn_get(removed.as_bytes()),
            Err(AppError::Scraper(_))
        ));
        let inactive = b"<link rel='canonical' href='https://www.youporn.com/watch/video-inactive/' /><meta property='og:title' content='Inactive' />";
        assert!(parse_youporn_get(inactive).is_err());
        let no_title = get_html().replace("og:title", "removed");
        assert!(parse_youporn_get(no_title.as_bytes()).is_err());
    }

    #[test]
    fn test_parse_youporn_newest_top_and_category_grids() {
        let html = page(
            "MOST RECENT VIDEOS",
            &format!("{YP_CARD_PORNSTAR}{YP_CARD_OLD}"),
            r##"<div class="title-bar"><h2 class="title-text">Related Categories</h2></div>
<div id="categoryBoxWrapper" class="relatedCategories" data-testid="related-categories"><a href="/category/amateur/" class="categoryBox tm_categoryBox">Amateur</a></div>"##,
        );
        let pruned = slice_youporn_list(&html);
        assert!(!pruned.contains("head_bloat"));
        assert!(!pruned.contains("lesbian stepmom"));
        assert!(!pruned.contains("TrafficJunky Footer Ad"));

        let res = parse_youporn_list(html.as_bytes(), "u").expect("list");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["189700021", "17110457"]);

        let item = &res.data[0];
        assert_eq!(
            item.title.as_deref(),
            Some("Behind the Scenes! Real life making Porn! Mom Anal Training!")
        );
        assert_eq!(
            item.image.as_deref(),
            Some(
                "https://fi1-ph.ypncdn.com/videos/202406/28/454465551/original/(m=eafT8f)(mh=TF51NCYCnmjr9n7L)0.jpg"
            )
        );
        assert_eq!(item.duration.as_deref(), Some("35:38"));
        assert_eq!(item.views.as_deref(), Some("385K"));
        assert_eq!(item.rating.as_deref(), Some("82%"));
        assert_eq!(
            item.video.as_deref(),
            Some("https://www.youporn.com/embed/189700021/")
        );

        let old = &res.data[1];
        assert_eq!(
            old.title.as_deref(),
            Some("Short haired enby pegs husband & more (11min of 28)")
        );
        assert!(old.duration.is_none());
        assert_eq!(old.views.as_deref(), Some("423K"));
        assert_eq!(old.rating.as_deref(), Some("98%"));
    }

    #[test]
    fn test_parse_youporn_front_page_keeps_every_video_row_once() {
        let html = page(
            "FREE PORN VIDEOS RECOMMENDED TO YOU",
            YP_CARD_PORNSTAR,
            &format!(
                r##"<section class="js_hot_videos_row hotVideosInCountry carousel-wrapper" data-testid="video-section"><div class='js_scrollableContent list-container clearfix'>{YP_CARD_OLD}{YP_CARD_PORNSTAR}</div></section>
<div class="title-bar"><h2 class="title-text">TOP CHANNELS</h2></div>
<div class="full-row-thumbs mostRecent-videos tm_mostRecent_videos_section" data-testid="video-section">{YP_CARD_OLD}</div>"##
            ),
        );
        let res = parse_youporn_list(html.as_bytes(), "u").expect("front");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["189700021", "17110457"]);
    }

    #[test]
    fn test_parse_youporn_uploader_and_search_grids_skip_other_sections() {
        let after_list = format!(
            r##"<div data-testid="related_channels_section" class="js_related_results_wrapper scrollable-carousel">
<section class="js_related_channels carousel-wrapper" aria-label="Related Channels"><h2 class="title-text">RELATED CHANNELS</h2>{YP_CARD_ELSEWHERE}</section></div>
<section class="js_pornstar_search_results carousel-wrapper" aria-label="Pornstar search results">{YP_CARD_ELSEWHERE}</section>
<section class="js_related_pornstars carousel-wrapper" aria-label="Related Pornstars">{YP_CARD_ELSEWHERE}</section>
<div class="related-searches tm_related_search_terms"><a class='button bubble-porntag' href="/search/?query=stepmom">stepmom</a></div>"##
        );
        let html = page(
            "Futanari",
            &format!("{YP_CARD_OLD}{YP_CARD_PORNSTAR}"),
            &after_list,
        );
        let res = parse_youporn_list(html.as_bytes(), "u").expect("uploader");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["17110457", "189700021"]);
    }

    #[test]
    fn test_parse_youporn_list_without_cards_is_empty_not_the_footer() {
        let html = format!(
            r##"<!DOCTYPE html><html><body>{YP_HEADER}
<div id="mainContent"><h1 class="name-title">Nobody</h1></div>
<footer role="contentinfo">{YP_CARD_ELSEWHERE}</footer>
</body></html>"##
        );
        assert!(
            parse_youporn_list(html.as_bytes(), "u")
                .expect("an empty page is ok")
                .data
                .is_empty()
        );
    }

    #[test]
    fn test_parse_youporn_list_recovers_after_pagination_in_a_placeholder_card() {
        let html = page(
            "MOST RECENT VIDEOS",
            &format!(
                r##"<article class="video-box pc"><div id="pagination">top</div></article>{YP_CARD_PORNSTAR}{YP_CARD_OLD}"##
            ),
            r##"<section class="js_related_channels carousel-wrapper">CARD_ELSEWHERE</section>"##,
        )
        .replace("CARD_ELSEWHERE", YP_CARD_ELSEWHERE);
        assert!(!slice_youporn_list(&html).contains("189700021"));
        let res = parse_youporn_list(html.as_bytes(), "u").expect("list");
        assert_eq!(ids(&res), vec!["189700021", "17110457"]);
    }

    #[test]
    fn test_parse_youporn_empty_grid_ignores_the_related_carousel() {
        let related = format!(
            r##"<div data-testid="related_channels_section" class="js_related_results_wrapper scrollable-carousel">
<section class="js_related_channels carousel-wrapper">{YP_CARD_ELSEWHERE}</section></div>"##
        );
        for grid in ["", r#"<article class="video-box pc"></article>"#] {
            let html = page("Nobody", grid, &related);
            assert!(
                parse_youporn_list(html.as_bytes(), "u")
                    .expect("empty grid")
                    .data
                    .is_empty(),
                "{grid}"
            );
        }
    }

    #[test]
    fn test_parse_youporn_card_without_watch_link_is_skipped() {
        let html = page(
            "MOST RECENT VIDEOS",
            &format!(
                "{}{YP_CARD_OLD}",
                YP_CARD_PORNSTAR.replace("/watch/189700021/", "/channel/futanari/")
            ),
            "",
        );
        let res = parse_youporn_list(html.as_bytes(), "u").expect("list");
        assert_eq!(ids(&res), vec!["17110457"]);
    }

    #[test]
    fn test_parse_youporn_related_uses_related_grid_only() {
        let html = get_html();
        let res = parse_youporn_related(html.as_bytes(), "u").expect("related");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["189700021", "17110457"]);
        assert!(parse_youporn_related(b"<html><body></body></html>", "u").is_err());
    }

    const YP_CATEGORIES_HTML: &str = r##"<!DOCTYPE html><html><body>
<header><a href="/category/transgender/" class="menu_elem_text">Transgender</a></header>
<div class="categoriesList"><a href="/category/verifiedamateurs/" class="categoryBox tm_categoryBox"><p class="tm_category_title">Verified Amateurs</p></a></div>
<div class="title-bar"><h2 class="title-text tm_all_categories_section">All porn categories</h2></div>
<div id="categoryBoxWrapperAll" class="categoriesList tm_categoriesList">
    <a href="/category/amateur/" class="categoryBox tm_categoryBox">
        <div class="link-container">
            <img src="" data-src="https://fi1.ypncdn.com/amateur.jpg" alt="Amateur" class="js_lazy">
            <div class="categoryTitle">
                <p class="tm_category_title" data-testid="related-category-name">Amateur
                    <br>
                    <span>
                        1,071,757
                        videos
                    </span>
                </p>
            </div>
        </div>
    </a>
    <a href="/category/arab/" class="categoryBox tm_categoryBox">
        <div class="link-container"><img src="" data-src="https://fi1.ypncdn.com/arab.jpg" alt="Arab" class="js_lazy"><div class="categoryBG"></div></div>
    </a>
    <a href="/category/youngandold/" class="categoryBox tm_categoryBox"><p class="tm_category_title">Young (18+) and Old<br><span>36,726 videos</span></p></a>
    <a href="/category/popular-with-women/" class="categoryBox tm_categoryBox"><p class="tm_category_title">Popular With Women</p></a>
    <a href="/category/amateur/" class="categoryBox tm_categoryBox"><p class="tm_category_title">Amateur</p></a>
    <a href="/category/" class="categoryBox tm_categoryBox"><p class="tm_category_title">Broken</p></a>
    <a href="/category/bad..id/" class="categoryBox tm_categoryBox"><p class="tm_category_title">Bad</p></a>
    <a href="/category/blank/" class="categoryBox tm_categoryBox"><p class="tm_category_title"> </p></a>
</div>
<div class="title-bar"><h2 class="title-text">Popular by Country</h2></div>
<ul class="countries-list tm_country_list"><li><a href="/category/country-link/" class="categoryBox">Country</a></li></ul>
<footer role="contentinfo"></footer>
</body></html>"##;

    #[test]
    fn test_parse_youporn_categories_in_site_order() {
        let res = parse_youporn_categories(YP_CATEGORIES_HTML.as_bytes(), "u").expect("categories");
        let pairs: Vec<(&str, &str)> = res
            .data
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("amateur", "Amateur"),
                ("arab", "Arab"),
                ("youngandold", "Young (18+) and Old"),
                ("popular-with-women", "Popular With Women"),
            ]
        );
        assert_no_none(&serde_json::to_value(&res).unwrap());
        assert!(parse_youporn_categories(b"<html></html>", "u").is_err());
    }
}
