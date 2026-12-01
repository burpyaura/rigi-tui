use super::{extract_array, get_bool, get_num, get_str, RigiClient};
use anyhow::{anyhow, Result};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Series {
    pub id: String,
    pub title: String,
    pub total_episodes: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Episode {
    pub number: Option<f64>,
    pub title: String,
    pub is_unlocked: Option<bool>,
    pub free_upto: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct EpisodeDetail {
    pub episode: Episode,
    pub cookie_plain: Option<String>,
    pub video_url: Option<String>,
}

const SERIES_ID_KEYS: &[&str] = &["id", "_id", "seriesId", "series_id"];
const TITLE_KEYS: &[&str] = &["title", "name", "seriesTitle", "seriesName"];
const EP_ID_KEYS: &[&str] = &["id", "_id", "episodeId", "episode_id"];
const EP_NUM_KEYS: &[&str] = &["episodeNumber", "number", "episodeNo", "episode"];
const EP_UNLOCK_KEYS: &[&str] = &["isUnlocked", "unlocked", "isFree", "isUnlockedForUser"];
const VIDEO_URL_KEYS: &[&str] = &[
    "videoUrl",
    "url",
    "streamUrl",
    "video",
    "sourceUrl",
    "mediaUrl",
    "playbackUrl",
    "hlsUrl",
    "videoLink",
    "link",
];
const COOKIE_KEYS: &[&str] = &["cookie"];

/// Cursor (ya koi bhi query value) ko URL-safe karta hai.
///
/// Server ka cursor opaque string hai — usme `&`, `=`, `+` aa sakta hai,
/// jo query string tod dete hain. Isliye percent-encode karte hain.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}


impl Series {
    pub fn from_value(v: &Value) -> Option<Self> {
        let id = get_str(v, SERIES_ID_KEYS)?;
        let title = get_str(v, TITLE_KEYS).unwrap_or_else(|| "(untitled)".into());
        Some(Self {
            id,
            title,
            total_episodes: get_num(v, &["totalEpisodes", "episodesCount", "episodeCount"]),
        })
    }
}

impl Episode {
    /// Server entitlement pe based lock state.
    /// Detail response `isUnlocked` authoritative hai; list mein sirf `freeUpto` hota hai
    /// (app ka rule: episode number <= freeUpto → free, uske baad locked).
    pub fn is_locked(&self) -> bool {
        if let Some(u) = self.is_unlocked {
            return !u;
        }
        match (self.number, self.free_upto) {
            (Some(n), Some(f)) => n > f,
            _ => false,
        }
    }

    pub fn from_value(v: &Value) -> Option<Self> {
        get_str(v, EP_ID_KEYS)
            .or_else(|| get_num(v, EP_NUM_KEYS).map(|n| n.to_string()))?;
        let title = get_str(v, TITLE_KEYS)
            .filter(|t| !t.trim().is_empty())
            .or_else(|| {
                get_num(v, EP_NUM_KEYS).map(|n| format!("Episode {}", n as i64))
            })
            .unwrap_or_else(|| "(untitled)".into());
        Some(Self {
            number: get_num(v, EP_NUM_KEYS),
            title,
            is_unlocked: get_bool(v, EP_UNLOCK_KEYS),
            free_upto: get_num(v, &["freeUpto"]),
        })
    }
}

/// Series page ka response.
///
/// Server `limit` ko ignore karta hai aur hamesha 30 items deta hai. Asli
/// pagination **cursor** se hoti hai — har response mein ek naya `cursor`
/// milta hai, jo agle page ke liye use hota hai. Aakhri page par `cursor`
/// `null` hota hai (list khatam).
#[derive(Clone, Debug)]
pub struct SeriesPage {
    pub list: Vec<Series>,
    pub cursor: Option<String>,
}

impl RigiClient {
    /// Cursor-based series pagination.
    ///
    /// `cursor = None` → pehla page. Aage badhne ke liye returned
    /// [`SeriesPage::cursor`] ko pass karo.
    pub fn get_series_page(&self, limit: u32, cursor: Option<&str>) -> Result<SeriesPage> {
        let mut url = format!("/series/all?limit={}", limit);
        if let Some(c) = cursor.filter(|c| !c.is_empty()) {
            url.push_str(&format!("&cursor={}", percent_encode(c)));
        }
        let resp = self.get(&url, true)?;
        let arr = extract_array(&resp, &["series", "items", "results", "list"]);
        let list: Vec<Series> = arr.iter().filter_map(Series::from_value).collect();
        if list.is_empty() {
            return Err(anyhow!(
                "Series list khali/nahi samjhi — RIGI_TUI_DEBUG=1 se shape dekhein"
            ));
        }
        Ok(SeriesPage {
            list,
            cursor: get_str(&resp, &["cursor"]),
        })
    }

    /// Saare episodes ek hi call mein milte hain — server `page`/`limit`
    /// ignore karta hai. Isliye client-side slicing karni padti hai.
    pub fn get_series_episodes(&self, series_id: &str) -> Result<Vec<Episode>> {
        let resp = self.get(
            &format!("/series/episodes?seriesId={}", series_id),
            true,
        )?;
        let arr = extract_array(&resp, &["episodes", "items", "results", "list", "data"]);
        let list: Vec<Episode> = arr
            .iter()
            .filter_map(|it| {
                let ep_val = it.get("episode").unwrap_or(it);
                let mut ep = Episode::from_value(ep_val)?;
                if ep.free_upto.is_none() {
                    ep.free_upto = it
                        .get("series")
                        .and_then(|s| get_num(s, &["freeUpto"]))
                        .or_else(|| get_num(&resp, &["freeUpto"]));
                }
                Some(ep)
            })
            .collect();
        if list.is_empty() {
            return Err(anyhow!(
                "Episodes khali/nahi samjhe — RIGI_TUI_DEBUG=1 se shape dekhein"
            ));
        }
        Ok(list)
    }

    pub fn get_series_episode(&self, series_id: &str, episode_number: f64, nonce: &str) -> Result<EpisodeDetail> {
        let resp = self.get(
            &format!(
                "/series/episode?seriesId={}&episodeNumber={}&nonceForPlayIntegrity={}",
                series_id, episode_number, nonce
            ),
            true,
        )?;
        let ep_val = resp.get("episode").cloned().unwrap_or_else(|| resp.clone());
        let episode = Episode::from_value(&ep_val)
            .ok_or_else(|| anyhow!("Episode object nahi mila response mein"))?;
        let cookie_enc = get_str(&ep_val, COOKIE_KEYS);
        let mut cookie_plain = None;
        if let Some(c) = &cookie_enc {
            match crate::api::crypto::decrypt_aes(c, crate::api::crypto::EPISODE_COOKIE_KEY) {
                Ok(dec) => cookie_plain = Some(dec),
                Err(_) => cookie_plain = Some(c.clone()),
            }
        }
        let video_url = get_str(&ep_val, VIDEO_URL_KEYS)
            .or_else(|| ep_val.get("content").and_then(|c| get_str(c, VIDEO_URL_KEYS)));
        if cookie_plain.is_none() && video_url.is_none() {
            return Err(anyhow!(
                "Episode data mein na cookie hai na video URL — entitlement check karein"
            ));
        }
        Ok(EpisodeDetail {
            episode,
            cookie_plain,
            video_url,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wrapper_episode_list() {
        let json = r#"[
            {"episode":{"id":"e1","episodeNumber":1,"title":""},"series":{"id":"s1","name":"S"}},
            {"episode":{"id":"e2","episodeNumber":2,"title":"Xyz"},"series":{"id":"s1","name":"S"}}
        ]"#;
        let v: Value = serde_json::from_str(json).unwrap();
        let arr = extract_array(&v, &["episodes", "items", "results", "list", "data"]);
        let list: Vec<Episode> = arr
            .iter()
            .filter_map(|it| Episode::from_value(it.get("episode").unwrap_or(it)))
            .collect();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].title, "Episode 1");
        assert_eq!(list[1].title, "Xyz");
        assert_eq!(list[1].number, Some(2.0));
    }

    #[test]
    fn parses_nested_video_url_and_unlock() {
        let json = r#"{"episode":{"id":"e1","episodeNumber":1,"title":"T","isUnlocked":true,
            "content":{"videoUrl":"https://content.example.com/x.m3u8"}}}"#;
        let v: Value = serde_json::from_str(json).unwrap();
        let ep_val = v.get("episode").unwrap();
        let url = get_str(ep_val, VIDEO_URL_KEYS)
            .or_else(|| ep_val.get("content").and_then(|c| get_str(c, VIDEO_URL_KEYS)));
        assert_eq!(url.as_deref(), Some("https://content.example.com/x.m3u8"));
        let ep = Episode::from_value(ep_val).unwrap();
        assert_eq!(ep.is_unlocked, Some(true));
    }

    #[test]
    fn parses_series_with_name_key() {
        let json = r#"[{"id":"s1","name":"Show Name","description":"..."}]"#;
        let v: Value = serde_json::from_str(json).unwrap();
        let arr = extract_array(&v, &["series", "items", "results", "list"]);
        let s = Series::from_value(&arr[0]).unwrap();
        assert_eq!(s.id, "s1");
        assert_eq!(s.title, "Show Name");
    }
}
