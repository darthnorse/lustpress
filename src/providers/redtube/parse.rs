use super::{KINDS, build_redtube_url};
use crate::error::AppError;
use crate::model::{
    CategoriesResponse, Category, SearchItem, SearchResponse, Uploader, VideoDetails, VideoResponse,
};
use crate::providers::listing::{is_alnum_token, is_valid_path_id};
use crate::util::{
    absent, elem_first, is_valid_id, long_date, second_to_minute, select_all, select_first,
    slice_before_footer, slice_head_meta, slice_list_window, slice_tag_window, static_selector,
    text_of,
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
    LazyLock::new(|| static_selector("meta[property='og:video:duration']"));
static SEL_VIEWS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.video_view_count > span.video_view_count_item"));
static SEL_RATING: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.rating_percent.js_rating_percent"));
static SEL_PUBLISH: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.video-infobox-date-added"));
static SEL_PLAYER: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("meta[name='twitter:player']"));
static SEL_TAGS: LazyLock<Option<Selector>> = LazyLock::new(|| {
    static_selector(
        "a.item.video_carousel_item.video_carousel_category, a.item.video_carousel_item.video_carousel_tag",
    )
});
static SEL_MODELS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("div.pornstar-name.pornstarPopupWrapper > a"));
static SEL_UPLOADER: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.video-infobox-uploader-name a.video-infobox-link"));

static SEL_CARD: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("li.videoblock_list"));
static SEL_CARD_LINK: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("a.video_link[href]"));
static SEL_CARD_TITLE: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("a.video-title-text[title]"));
static SEL_CARD_IMG: LazyLock<Option<Selector>> = LazyLock::new(|| static_selector("img"));
static SEL_CARD_DURATION: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector(".tm_video_duration"));
static SEL_CARD_VIEWS: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("span.info-views"));

static SEL_CATEGORY: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("ul#categories_list_block li.category_item"));
static SEL_CATEGORY_LINK: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("a.category_item_link[href]"));
static SEL_CATEGORY_NAME: LazyLock<Option<Selector>> =
    LazyLock::new(|| static_selector("strong.tm_cat_name"));

const RT_LIST_STARTS: &[&str] = &[
    "id=\"block_browse\"",
    "id=\"free_porn_videos_section\"",
    "id=\"videolist_results_container\"",
    "id=\"profile_videos\"",
    "id=\"related_videos_center\"",
];

const RT_LIST_ENDS: &[&str] = &[
    "id=\"w_pagination\"",
    "id=\"watch_it_again_section\"",
    "id=\"top_rated_playlists_section\"",
    "id=\"related_pornstars_section\"",
    "id=\"related_channels_section\"",
    "id=\"appearing_ps_section\"",
    "id=\"pornstarlist_results\"",
    "id=\"channel_list_results\"",
    "id=\"more_related_videos\"",
    "id=\"footer_wrapper\"",
    "<footer",
];

const CATEGORY_PREFIX: &str = "/redtube/";

fn slice_redtube_get_head(html: &str) -> Option<&str> {
    slice_head_meta(
        html,
        &[
            "rel=\"canonical\"",
            "rel='canonical'",
            "property=\"og:",
            "name=\"twitter:player\"",
        ],
    )
}

fn slice_redtube_get_details(html: &str) -> Option<&str> {
    slice_tag_window(
        html,
        &[
            "video_carousel_item",
            "video_view_count",
            "js_rating_percent",
            "id=\"video-infobox\"",
            "pornstarPopupWrapper",
        ],
        &[
            "id=\"related_videos_tab\"",
            "id=\"related_videos_center\"",
            "class=\"video_link",
            "id=\"under-player-comments\"",
            "id=\"footer_wrapper\"",
            "<footer",
        ],
    )
}

/// Slices a listing page to its main video grid, leaving out the "watch it again",
/// playlist, pornstar and channel rows, pagination, footer and the side menu panels after it.
pub(crate) fn slice_redtube_list(html: &str) -> &str {
    slice_list_window(html, RT_LIST_STARTS, RT_LIST_ENDS)
}

fn meta_content(doc: &Html, sel: &Option<Selector>) -> Option<String> {
    select_first(doc, sel)
        .and_then(|el| el.value().attr("content"))
        .and_then(absent)
}

fn video_id(href: &str) -> Option<String> {
    let id = href
        .split('?')
        .next()?
        .trim_matches('/')
        .rsplit('/')
        .next()?;
    is_alnum_token(id).then(|| id.to_string())
}

fn views_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let count = trimmed
        .strip_suffix(" views")
        .or_else(|| trimmed.strip_suffix(" view"))
        .unwrap_or(trimmed);
    absent(count)
}

fn extract_uploader(doc: &Html) -> Option<Uploader> {
    let link = select_first(doc, &SEL_UPLOADER)?;
    let id = link
        .value()
        .attr("href")?
        .trim_matches('/')
        .replace('+', "-");
    if !is_valid_path_id(&id, KINDS) {
        return None;
    }
    Some(Uploader {
        name: text_of(link)?,
        id,
    })
}

fn extract_models(doc: &Html) -> Vec<String> {
    let mut models: Vec<String> = Vec::new();
    for name in select_all(doc, &SEL_MODELS).filter_map(text_of) {
        if !models.contains(&name) {
            models.push(name);
        }
    }
    models
}

fn extract_redtube_get(head_doc: &Html, details_doc: &Html) -> Option<VideoResponse> {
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
        .and_then(|el| el.value().attr("data-percent"))
        .and_then(absent)
        .map(|p| format!("{p}%"));

    let tags = select_all(details_doc, &SEL_TAGS)
        .filter(|el| {
            !el.value()
                .attr("href")
                .is_some_and(|h| h.starts_with("/inyourlanguage"))
        })
        .filter_map(text_of)
        .collect();

    let assets: Vec<String> = [meta_content(head_doc, &SEL_PLAYER), image.clone()]
        .into_iter()
        .flatten()
        .collect();

    Some(VideoResponse {
        success: true,
        data: VideoDetails {
            title,
            image,
            duration,
            views: select_first(details_doc, &SEL_VIEWS)
                .and_then(|el| views_text(&el.text().collect::<String>())),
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
        source: build_redtube_url(&id),
        assets,
    })
}

pub fn parse_redtube_get(body: &[u8]) -> Result<VideoResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);

    if let (Some(head_slice), Some(details_slice)) = (
        slice_redtube_get_head(&html_str),
        slice_redtube_get_details(&html_str),
    ) {
        let head_doc = Html::parse_document(head_slice);
        let details_doc = Html::parse_document(details_slice);
        let res = extract_redtube_get(&head_doc, &details_doc);
        drop(head_doc);
        drop(details_doc);

        if let Some(res) = res {
            return Ok(res);
        }
    }

    let document = Html::parse_document(slice_before_footer(&html_str));
    extract_redtube_get(&document, &document)
        .ok_or_else(|| AppError::Scraper("No video found".to_string()))
}

fn card_image(card: &ElementRef<'_>) -> Option<String> {
    let img = elem_first(card, &SEL_CARD_IMG)?;
    ["data-src", "src", "data-o_thumb"]
        .into_iter()
        .filter_map(|attr| img.value().attr(attr))
        .find(|src| src.starts_with("http"))
        .and_then(absent)
}

fn extract_card(card: ElementRef<'_>) -> Option<SearchItem> {
    let id = elem_first(&card, &SEL_CARD_LINK)
        .and_then(|a| a.value().attr("href"))
        .and_then(video_id)?;

    let title = elem_first(&card, &SEL_CARD_TITLE)
        .and_then(|a| a.value().attr("title"))
        .and_then(absent)
        .or_else(|| {
            elem_first(&card, &SEL_CARD_IMG)
                .and_then(|img| img.value().attr("alt"))
                .and_then(absent)
        });

    Some(SearchItem {
        link: build_redtube_url(&id),
        title,
        image: card_image(&card),
        duration: elem_first(&card, &SEL_CARD_DURATION).and_then(text_of),
        rating: None,
        views: elem_first(&card, &SEL_CARD_VIEWS)
            .and_then(text_of)
            .filter(|v| !v.ends_with('%')),
        uploader: None,
        video: Some(format!("https://embed.redtube.com/?id={id}")),
        id,
    })
}

fn extract_cards(html: &str) -> Vec<SearchItem> {
    let document = Html::parse_document(html);
    select_all(&document, &SEL_CARD)
        .filter_map(extract_card)
        .collect()
}

/// Falls back to everything before the footer, never the whole page: the side menu
/// panels after the footer carry recommended and trending cards on every page.
fn extract_list(html_str: &str) -> Vec<SearchItem> {
    let sliced = slice_redtube_list(html_str);
    let items = extract_cards(sliced);
    let before_footer = slice_before_footer(html_str);
    if items.is_empty() && before_footer.len() != sliced.len() {
        return extract_cards(before_footer);
    }
    items
}

pub fn parse_redtube_list(body: &[u8], url: &str) -> Result<SearchResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);
    Ok(SearchResponse {
        success: true,
        data: extract_list(&html_str),
        source: url.to_string(),
    })
}

pub fn parse_redtube_related(body: &[u8], url: &str) -> Result<SearchResponse, AppError> {
    let res = parse_redtube_list(body, url)?;
    if res.data.is_empty() {
        return Err(AppError::Scraper("No result found".to_string()));
    }
    Ok(res)
}

fn extract_category(item: ElementRef<'_>) -> Option<Category> {
    let link = elem_first(&item, &SEL_CATEGORY_LINK)?;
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
        name: elem_first(&link, &SEL_CATEGORY_NAME).and_then(text_of)?,
    })
}

pub fn parse_redtube_categories(body: &[u8], url: &str) -> Result<CategoriesResponse, AppError> {
    let html_str = String::from_utf8_lossy(body);
    let sliced = slice_list_window(
        &html_str,
        &["id=\"categories_list_block\""],
        &["id=\"footer_wrapper\"", "<footer"],
    );
    let mut seen = HashSet::new();
    let data: Vec<Category> = {
        let document = Html::parse_document(sliced);
        select_all(&document, &SEL_CATEGORY)
            .filter_map(extract_category)
            .filter(|c| seen.insert(c.id.clone()))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::listing::is_valid_path_id;
    use crate::providers::redtube::{KINDS, build_redtube_url};
    use crate::providers::test_support::assert_no_none;

    #[test]
    fn test_redtube_static_selectors_compile() {
        assert!(SEL_CANONICAL.is_some());
        assert!(SEL_OG_TITLE.is_some());
        assert!(SEL_OG_IMAGE.is_some());
        assert!(SEL_OG_DURATION.is_some());
        assert!(SEL_VIEWS.is_some());
        assert!(SEL_RATING.is_some());
        assert!(SEL_PUBLISH.is_some());
        assert!(SEL_PLAYER.is_some());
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
            assert_eq!(build_redtube_url(&item.id), item.link);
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

    const RT_GET_HTML: &str = r##"<!DOCTYPE html>
<html>
<head>
    <link rel="canonical" href="https://www.redtube.com/5123791" />
    <meta property="og:title" content="abella danger watches her milf crush fuck a guy!" />
    <meta property="og:image" content="https://ei.rdtcdn.com/m=eaSaaTbWx/media/videos/201803/21/5123791/original/12.jpg" />
    <meta property="og:video:duration" content="450" />
    <meta name="twitter:player" content="https://embed.redtube.com/?id=5123791" />
</head>
<body>
<div id="video_tags_carousel" class="owl-carousel">
    <a class="item video_carousel_item video_carousel_category" href="/redtube/bigtits">Big Tits</a>
    <a class="item video_carousel_item video_carousel_category" href="/redtube/milf">MILF</a>
    <a class="item video_carousel_item video_carousel_tag tm_video_carousel_tag" href="/?search=high+heels">
                High Heels</a>
    <a class="item video_carousel_item video_carousel_tag tm_video_carousel_tag" href="/inyourlanguage/en">
                Porn in English</a>
</div>
<div id="video_actions">
    <div class="video_view_count">
        <span class="video_view_count_item" data-testid="video-view-count">12.2M views</span>
        <span class="video_view_count_item"><a href="/login" class="add_comment js_trigger_login">Comments (7)</a></span>
    </div>
    <div class="rating_percent js_rating_percent" data-percent="74" data-testid="video-rating-percent">74%</div>
</div>
<div id="video-infobox" data-testid="watch-uploader-info">
    <div class="video-infobox-uploader-info">
        <span class="video-infobox-uploader-name">
            <a class="video-infobox-link" href="/channels/sweetsinner">Sweet Sinner</a>
        </span>
        <span class="video-infobox-date-added">Published on March 21, 2018</span>
        <span class="video-infobox-featured">Featured  8 years ago</span>
    </div>
    <div class="video-infobox-ps-wrap joinUsNow">
        <div class="video-infobox-content">
            <div class ="pornstar-name pornstarPopupWrapper">
                <a  href="/pornstar/abella+danger">Abella Danger</a>,
                <div class="popupBoxContent">
                    <ul id="infoPopup_ps_block" class="ps_list "><li class="ps_info tm_pornstar_box"><div class="ps_info_wrapper">
                        <a aria-label="Abella Danger" class="tm_pornstar_link pornstar_link" href="/pornstar/abella+danger"><div class="ps_info_rank">Rank: 8</div></a>
                        <a class="ps_info_name js_mpop js-pop tm_pornstar_name" href="/pornstar/abella+danger">Abella Danger</a>
                    </div><div class="subscribe_button_wrap"><a class="js_subscribe_button subscribe_button" href="/login">Subscribe</a></div></li></ul>
                </div>
            </div>
            <div class ="pornstar-name pornstarPopupWrapper">
                <a  href="/pornstar/logan+pierce">Logan Pierce</a>
            </div>
        </div>
    </div>
</div>
<div id="related_videos_tab" class="tab-block-content tab-block-active">
<ul id="related_videos_center"  class="clearfix hide_related_videos videos_grid tm_relatedVideos" >
RELATED_CARDS
</ul>
</div>
<div id="more_related_videos"><div id="more_related_videos_btn">Show more</div></div>
<div id="under-player-comments" class="video-wrapper">Comments</div>
<div id="footer_wrapper" class="tm_footer_wrapper"><div class="footer">Redtube Footer Bloat</div></div>
<div id="side_menu_panels_app">
<ul id="recommended_videos_menu_block"  class="clearfix videos_inline" >SIDEBAR_CARD</ul>
</div>
</body>
</html>"##;

    const RT_CARD_AMATEUR: &str = r##"<li id="browse_316534231"
                class="js-pop thumbnail-card js_thumbContainer  videoblock_list tm_video_link   tm_video_block  "
                data-video-id="316534231" data-uploader-type="amateur" data-uploader-name="Micooowww" data-testid="video-box">
    <div class="video_block_wrapper js_mediaBookBounds ">
        <span class="video_thumb_wrap">
<a data-testid="plw_video_thumbnail_link" class="video_link tm_video_link js_wrap_trigger_login js_mpop js-pop tm_video_link" href="/316534231"     data-video-id="316534231">
    <picture class="js_thumbPicTag video_thumb_image">
        <source type="image/webp" data-srcset="https://pix-cdn77.rdtcdn.com/c6531/videos/202612/09/72196455/original_72196455.mp4/plain/rs:fit:304:171/vts:688?hash=lA4w&amp;validto=1796927532 1x">
        <img id="img_browse_316534231"
            data-o_thumb="https://pix-cdn77.rdtcdn.com/c6531/videos/202612/09/72196455/original_72196455.mp4/plain/rs:fit:224:126/vts:688?hash=O_0Y&amp;validto=1796927532"
            alt="ENAK MENDESAH PACARKU HIJAB &amp; PART 2"
            class="lazy img_video_list js_thumbImageTag thumb"
            src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAJCAQAAACRI2S5AAAAEElEQVR42mNkIAAYRxWAAQAG9gAKqv6+AwAAAABJRU5ErkJggg=="
            data-src="https://pix-cdn77.rdtcdn.com/c6531/videos/202612/09/72196455/original_72196455.mp4/plain/rs:fit:304:171/vts:688?hash=lA4w&amp;validto=1796927532">
    </picture>
    <div class="duration">
        <span class="video-properties tm_video_duration">15:18</span>
    </div>
</a>
        </span>
        <div class="thumb-info-wrapper">
            <div class="video-title-wrapper">
                <a title="ENAK MENDESAH PACARKU HIJAB &amp; PART 2" class="video-title-text js-pop tm_video_title " href="/316534231">ENAK MENDESAH PACARKU HIJAB &amp; PART 2</a>
            </div>
            <div class="info-views-container block">
                <div class="author-title-container"><a class="author-title-text " href="/amateur/anjar07">Micooowww</a></div>
                <div class="performers-list"></div>
            </div>
            <div class="info-views-container">
                <div class="view-rating-container">
                    <i class="rt_icon rt_Menu_Video_MostViewed"></i> <span class='info-views'>10</span>
                    <i class="rt_icon rt_Like_Thumbs_Up tm_rt_Like_Thumbs_Up"></i> <span class='info-views'>0%</span>
                </div>
            </div>
        </div>
    </div>
</li>"##;

    const RT_CARD_CHANNEL: &str = r##"<li id="tags_videos_5123791"
                class="js-pop thumbnail-card js_thumbContainer  videoblock_list tm_video_link   tm_video_block  "
                data-video-id="5123791" data-uploader-type="channel" data-uploader-name="SweetSinner" data-testid="video-box">
    <div class="video_block_wrapper js_mediaBookBounds ">
        <span class="video_thumb_wrap">
<a data-testid="plw_video_thumbnail_link" class="video_link tm_video_link js_wrap_trigger_login js_mpop js-pop " href="/5123791"     data-video-id="5123791">
    <picture class="js_thumbPicTag video_thumb_image">
        <img id="img_tags_videos_5123791"
            alt="abella danger watches her milf crush fuck a guy!"
            class="lazy img_video_list js_thumbImageTag thumb"
            src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAJCAQAAACRI2S5AAAAEElEQVR42mNkIAAYRxWAAQAG9gAKqv6+AwAAAABJRU5ErkJggg=="
            data-src="https://ei.rdtcdn.com/m=eW0Q8f/media/videos/201803/21/5123791/original/12.jpg">
    </picture>
</a>
        </span>
        <div class="thumb-info-wrapper">
            <div class="video-title-wrapper">
                <a title="abella danger watches her milf crush fuck a guy!" class="video-title-text js-pop tm_video_title " href="/5123791">abella danger watches her milf crush fuck a guy!</a>
            </div>
            <div class="info-views-container block">
                <div class="author-title-container"><a class="author-title-text " href="/channels/sweetsinner">SweetSinner</a></div>
                <div class="performers-list"><a class="channel-performer" href="/pornstar/abella+danger" title="Abella Danger">Abella Danger</a></div>
            </div>
            <div class="info-views-container">
                <div class="view-rating-container">
                    <i class="rt_icon rt_Menu_Video_MostViewed"></i> <span class='info-views'>None</span>
                </div>
            </div>
        </div>
    </div>
</li>"##;

    const RT_AD_CARD: &str = r##"<li class="thumbnail-card videoblock_list "><div class="video_block_wrapper"><div class="l3yiuv3tk9p0k7pt81bumvnd"><ins class='adsbytrafficjunky' data-site-id='16'></ins></div></div></li>"##;

    const RT_CARD_ELSEWHERE: &str = r##"<li class="js-pop thumbnail-card videoblock_list tm_video_block" data-video-id="999000111">
    <a class="video_link tm_video_link js-pop " href="/999000111"><img alt="Not part of the listing" data-src="https://ei.rdtcdn.com/elsewhere.jpg"><div class="duration"><span class="tm_video_duration">1:00</span></div></a>
</li>"##;

    fn page(list_open: &str, cards: &str, after_list: &str) -> String {
        format!(
            r##"<!DOCTYPE html><html><head><script>var head_bloat = 1;</script></head><body>
<div id="content_container" class="tm_content_container">
{list_open}
{RT_AD_CARD}
{cards}
</ul>
{after_list}
<div id="w_pagination" class="clearfix tm_w_pagination"><ul id="w_pagination_list"><li><a href="?page=2">2</a></li></ul></div>
</div>
<div id="footer_wrapper" class="tm_footer_wrapper "><div id="footer-textcloud">Welcome to RedTube</div></div>
<div id="side_menu_panels_app"><ul id="recommended_videos_menu_block" class="clearfix videos_inline">{RT_CARD_ELSEWHERE}</ul></div>
</body></html>"##
        )
    }

    fn section(id: &str) -> String {
        format!(
            r##"<div id="{id}" class="section_wrapper content_limit"><ul class="videos_grid">{RT_CARD_ELSEWHERE}</ul></div>"##
        )
    }

    fn get_html() -> String {
        RT_GET_HTML
            .replace(
                "RELATED_CARDS",
                &format!("{RT_CARD_AMATEUR}{RT_AD_CARD}{RT_CARD_CHANNEL}"),
            )
            .replace("SIDEBAR_CARD", RT_CARD_ELSEWHERE)
    }

    fn with_uploader(link: &str) -> String {
        get_html().replace(
            r#"<a class="video-infobox-link" href="/channels/sweetsinner">Sweet Sinner</a>"#,
            link,
        )
    }

    const RT_CATEGORIES_HTML: &str = r##"<!DOCTYPE html><html><body>
<div id="categories_list_section" class="clearfix tm_categories_list_section">
<ul id="categories_list_block" class="tm_cat_block  ">
    <li id="categories_list_block_6" class="category_item category_tracker_item tm_cat_item " data-category_id="6">
        <div class="category_item_wrapper tm_cat_wrapper">
            <a aria-label="Amateur" href="/redtube/amateur" class="category_thumb_link js_mpop js-pop"><img class="lazy category_item_image tm_cat_thumb" data-src="https://ei.rdtcdn.com/amateur_001.jpg" alt="Amateur"/></a>
            <div class="category_item_info">
                <a class="category_item_link js_mpop js-pop tm_cat_link clearfix" href="/redtube/amateur"  >
                    <strong class="tm_cat_name">
                        Amateur                            </strong>
                </a>
                <span class="category_count tm_cat_count">1,060,069 videos</span>
            </div>
        </div>
    </li>
    <li class="category_item tm_cat_item"><div class="category_item_info"><a class="category_item_link tm_cat_link" href="/redtube/popular-with-women"><strong class="tm_cat_name">Popular With Women</strong></a></div></li>
    <li class="category_item tm_cat_item"><div class="category_item_info"><a class="category_item_link tm_cat_link" href="/redtube/anal"><strong class="tm_cat_name">Anal</strong></a></div></li>
    <li class="category_item tm_cat_item"><div class="category_item_info"><a class="category_item_link tm_cat_link" href="/redtube/amateur"><strong class="tm_cat_name">Amateur</strong></a></div></li>
    <li class="category_item tm_cat_item"><div class="category_item_info"><a class="category_item_link tm_cat_link" href="/redtube/"><strong class="tm_cat_name">Broken</strong></a></div></li>
    <li class="category_item tm_cat_item"><div class="category_item_info"><a class="category_item_link tm_cat_link" href="/redtube/bad..id"><strong class="tm_cat_name">Bad</strong></a></div></li>
    <li class="category_item tm_cat_item"><div class="category_item_info"><a class="category_item_link tm_cat_link" href="/redtube/blank"><strong class="tm_cat_name"> </strong></a></div></li>
</ul>
</div>
<div id="footer_wrapper" class="tm_footer_wrapper "></div>
<div id="categories_panel" class="side_menu_panel"><ul id="top_categories">
    <li class="category_item tm_cat_item"><a class="category_item_link tm_cat_link" href="/redtube/sidebar"><strong class="tm_cat_name">Sidebar</strong></a></li>
</ul></div>
</body></html>"##;

    #[test]
    fn test_parse_redtube_get_cleans_fields() {
        let html = get_html();
        let res = parse_redtube_get(html.as_bytes()).expect("RedTube get should pass");
        assert_eq!(res.data.id, "5123791");
        assert_eq!(
            res.data.title,
            "abella danger watches her milf crush fuck a guy!"
        );
        assert_eq!(res.data.duration.as_deref(), Some("7min, 30sec"));
        assert_eq!(res.data.views.as_deref(), Some("12.2M"));
        assert_eq!(res.data.rating.as_deref(), Some("74%"));
        assert!(res.data.upvoted.is_none());
        assert_eq!(res.data.uploaded.as_deref(), Some("2018-03-21"));
        assert_eq!(res.data.tags, vec!["Big Tits", "MILF", "High Heels"]);
        assert_eq!(res.data.models, vec!["Abella Danger", "Logan Pierce"]);
        let uploader = res.data.uploader.as_ref().expect("uploader");
        assert_eq!(uploader.name, "Sweet Sinner");
        assert_eq!(uploader.id, "channels/sweetsinner");
        assert!(is_valid_path_id(&uploader.id, KINDS));
        assert_eq!(res.source, build_redtube_url("5123791"));
        assert_eq!(
            res.assets,
            vec![
                "https://embed.redtube.com/?id=5123791",
                "https://ei.rdtcdn.com/m=eaSaaTbWx/media/videos/201803/21/5123791/original/12.jpg"
            ]
        );
        assert_no_none(&serde_json::to_value(&res).unwrap());
    }

    #[test]
    fn test_parse_redtube_get_uploader_kinds() {
        let res = parse_redtube_get(
            with_uploader(r#"<a class="video-infobox-link" href="/amateur/anjar07">Micooowww</a>"#)
                .as_bytes(),
        )
        .expect("get");
        let uploader = res.data.uploader.expect("amateur uploader");
        assert_eq!(uploader.name, "Micooowww");
        assert_eq!(uploader.id, "amateur/anjar07");

        let res = parse_redtube_get(
            with_uploader(
                r#"<a class="video-infobox-link" href="/pornstar/kathy+lee69">Kathy Lee69</a>"#,
            )
            .as_bytes(),
        )
        .expect("get");
        let uploader = res.data.uploader.expect("pornstar uploader");
        assert_eq!(uploader.name, "Kathy Lee69");
        assert_eq!(uploader.id, "pornstar/kathy-lee69");
        assert!(is_valid_path_id(&uploader.id, KINDS));

        for link in [
            r#"<a class="video-infobox-link" href="/users/someone">Someone</a>"#,
            r#"<a class="video-infobox-link" href="https://landing.example.com/">Join</a>"#,
            "",
        ] {
            let res = parse_redtube_get(with_uploader(link).as_bytes()).expect("get");
            assert!(res.data.uploader.is_none(), "{link}");
        }
    }

    #[test]
    fn test_parse_redtube_get_with_sparse_details() {
        let html = with_uploader("")
            .replace("video_view_count_item", "removed")
            .replace("js_rating_percent", "removed")
            .replace("video-infobox-date-added", "removed")
            .replace("og:video:duration", "removed")
            .replace("og:image", "removed")
            .replace("pornstarPopupWrapper", "removed");
        let res = parse_redtube_get(html.as_bytes()).expect("get");
        assert!(res.data.uploader.is_none());
        assert!(res.data.views.is_none());
        assert!(res.data.rating.is_none());
        assert!(res.data.uploaded.is_none());
        assert!(res.data.duration.is_none());
        assert!(res.data.image.is_none());
        assert!(res.data.models.is_empty());
        assert_eq!(res.assets, vec!["https://embed.redtube.com/?id=5123791"]);
        assert_no_none(&serde_json::to_value(&res).unwrap());
    }

    #[test]
    fn test_parse_redtube_get_relative_date_stays() {
        let html = get_html().replace("Published on March 21, 2018", "Published on 3 weeks ago");
        let res = parse_redtube_get(html.as_bytes()).expect("get");
        assert_eq!(res.data.uploaded.as_deref(), Some("3 weeks ago"));
    }

    #[test]
    fn test_parse_redtube_get_without_id_or_title_is_an_error() {
        let html = "<html><head><title>x</title></head><body><span class=\"video_view_count_item\">1</span></body></html>";
        assert!(matches!(
            parse_redtube_get(html.as_bytes()),
            Err(AppError::Scraper(_))
        ));
        let no_title = get_html().replace("og:title", "removed");
        assert!(parse_redtube_get(no_title.as_bytes()).is_err());
    }

    #[test]
    fn test_parse_redtube_front_page_skips_other_sections() {
        let html = page(
            r#"<div id="free_porn_videos_section" class="section_wrapper content_limit"><ul id="free_porn_videos_section" class="videos_grid"  data-testid="video_list">"#,
            RT_CARD_AMATEUR,
            &format!(
                "{}{}",
                section("watch_it_again_section"),
                section("top_rated_playlists_section")
            ),
        );
        let pruned = slice_redtube_list(&html);
        assert!(!pruned.contains("head_bloat"));
        assert!(!pruned.contains("999000111"));

        let res = parse_redtube_list(html.as_bytes(), "u").expect("front");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["316534231"]);
        let item = &res.data[0];
        assert_eq!(
            item.title.as_deref(),
            Some("ENAK MENDESAH PACARKU HIJAB & PART 2")
        );
        assert_eq!(
            item.image.as_deref(),
            Some(
                "https://pix-cdn77.rdtcdn.com/c6531/videos/202612/09/72196455/original_72196455.mp4/plain/rs:fit:304:171/vts:688?hash=lA4w&validto=1796927532"
            )
        );
        assert_eq!(item.duration.as_deref(), Some("15:18"));
        assert_eq!(item.views.as_deref(), Some("10"));
        assert_eq!(
            item.video.as_deref(),
            Some("https://embed.redtube.com/?id=316534231")
        );
    }

    #[test]
    fn test_parse_redtube_browse_and_uploader_grids() {
        for list_open in [
            r#"<div id="browse_section" class="browse_list_wrapper content_limit"><ul id="block_browse" class="videos_grid">"#,
            r#"<ul id="profile_videos" class="videos_grid">"#,
            r#"<div id="related_videos_tab" class="tab-block-content"><ul id="related_videos_center"  class="videos_grid" >"#,
        ] {
            let html = page(
                list_open,
                &format!("{RT_CARD_AMATEUR}{RT_CARD_CHANNEL}"),
                &format!(
                    "{}{}{}",
                    section("related_pornstars_section"),
                    section("related_channels_section"),
                    section("appearing_ps_section")
                ),
            );
            let res = parse_redtube_list(html.as_bytes(), "u").expect("list");
            assert_list_items(&res);
            assert_eq!(ids(&res), vec!["316534231", "5123791"], "{list_open}");
        }
    }

    #[test]
    fn test_parse_redtube_search_without_duration_or_views_omits_them() {
        let html = page(
            r#"<div id="videolist_results_container"><ul class="videos_grid">"#,
            RT_CARD_CHANNEL,
            &format!(
                "{}{}",
                section("pornstarlist_results"),
                section("channel_list_results")
            ),
        );
        let res = parse_redtube_list(html.as_bytes(), "u").expect("search");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["5123791"]);
        let item = &res.data[0];
        assert!(item.duration.is_none());
        assert!(item.views.is_none());
        assert_eq!(
            item.image.as_deref(),
            Some("https://ei.rdtcdn.com/m=eW0Q8f/media/videos/201803/21/5123791/original/12.jpg")
        );
    }

    #[test]
    fn test_parse_redtube_uploader_past_end_200_without_grid_ignores_sidebar() {
        let html = format!(
            r##"<!DOCTYPE html><html><body>
<div id="profileInfo">Micooowww Videos</div>
<div id="footer_wrapper" class="tm_footer_wrapper "></div>
<div id="side_menu_panels_app">
<ul id="recommended_videos_menu_block" class="clearfix videos_inline">{RT_CARD_ELSEWHERE}</ul>
<ul id="trending_videos_block" class="clearfix">{RT_CARD_ELSEWHERE}</ul>
</div>
</body></html>"##
        );
        assert!(
            parse_redtube_list(html.as_bytes(), "u")
                .expect("empty page is ok")
                .data
                .is_empty()
        );
    }

    #[test]
    fn test_parse_redtube_list_falls_back_after_premature_marker() {
        let premature = page(
            r#"<ul id="block_browse" class="videos_grid"><div id="w_pagination">top</div>"#,
            RT_CARD_AMATEUR,
            "",
        );
        assert!(!slice_redtube_list(&premature).contains("316534231"));
        let recovered = parse_redtube_list(premature.as_bytes(), "u")
            .expect("Adaptive fallback must recover cards after a premature marker");
        assert_eq!(ids(&recovered), vec!["316534231"]);
    }

    #[test]
    fn test_parse_redtube_related_uses_related_grid_only() {
        let html = get_html();
        let res = parse_redtube_related(html.as_bytes(), "u").expect("related");
        assert_list_items(&res);
        assert_eq!(ids(&res), vec!["316534231", "5123791"]);
        assert!(parse_redtube_related(b"<html><body></body></html>", "u").is_err());
    }

    #[test]
    fn test_parse_redtube_categories_in_site_order() {
        let res = parse_redtube_categories(RT_CATEGORIES_HTML.as_bytes(), "u").expect("categories");
        let pairs: Vec<(&str, &str)> = res
            .data
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("amateur", "Amateur"),
                ("popular-with-women", "Popular With Women"),
                ("anal", "Anal"),
            ]
        );
        assert_no_none(&serde_json::to_value(&res).unwrap());
        assert!(parse_redtube_categories(b"<html></html>", "u").is_err());
    }
}
