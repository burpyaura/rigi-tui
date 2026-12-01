use crate::api::series::{Episode, EpisodeDetail, Series, SeriesPage};
use crate::api::RigiClient;
use crate::player::{Backend, PlayerHandle};
use crate::proxy::ProxyHandle;
use crate::store::Store;
use std::sync::mpsc::Sender;

pub enum Msg {
    GuestDone(Result<(String, bool), String>),
    SendOtpDone(Result<Option<String>, String>),
    VerifyOtpDone(Result<String, String>),
    SeriesLoaded {
        page: u32,
        result: Result<SeriesPage, String>,
    },
    EpisodesLoaded {
        series_id: String,
        result: Result<Vec<Episode>, String>,
    },
    EpisodeLoaded {
        series_id: String,
        result: Result<EpisodeDetail, String>,
    },
    MpvExited,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Screen {
    Phone,
    Otp,
    Series,
    Episodes,
    Playing,
}

pub struct App {
    pub client: RigiClient,
    pub store: Store,
    pub tx: Sender<Msg>,
    pub screen: Screen,

    pub dialing_code: String,
    pub phone_input: String,
    pub otp_input: String,
    pub otp_field_code: bool,
    pub otp_hash: String,

    pub busy: bool,
    pub status: String,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub spinner_frame: usize,

    pub series: Vec<Series>,
    pub series_page: u32,
    pub series_sel: usize,
    pub series_auto_loaded: bool,
    pub series_exhausted: bool,
    /// Page `i` ko load karne ke liye use hua cursor. Page 0 ka cursor `None`
    /// hai (pehla page). Server page-number ignore karta hai — pagination
    /// cursor se hoti hai.
    pub series_cursors: Vec<Option<String>>,

    pub episodes: Vec<Episode>,
    /// Saare episodes (server ek hi call mein bhejta hai) — client-side
    /// slicing ke liye rakhte hain.
    pub episodes_all: Vec<Episode>,
    pub episodes_page: u32,
    pub ep_sel: usize,
    pub episodes_exhausted: bool,
    pub current_series: Option<Series>,

    pub player: Option<PlayerHandle>,
    pub playing_title: String,
    pub is_guest: bool,
    pub has_session: bool,
    pub backend: Backend,
    /// Pichhla khula episode — backend switch par dobara play karne ke liye.
    pub last_detail: Option<EpisodeDetail>,
    /// Cookie-injecting local proxy (external players ke liye). App ke saath
    /// zinda rehta hai taaki Termux khula rahe to video bhi chale.
    pub proxy: Option<ProxyHandle>,
    /// Proxy jis cookie ke saath chal raha hai — naya cookie aaye to proxy
    /// restart karna padta hai.
    pub proxy_cookie: Option<String>,
}

impl App {
    pub fn new(client: RigiClient, store: Store, tx: Sender<Msg>) -> Self {
        let creds = store.load();
        let has_token = creds.token.is_some();
        let is_guest = creds.is_guest.unwrap_or(false) && has_token;
        let backend = crate::player::default_backend();
        if let Some(t) = creds.token {
            client.set_token(t);
        }
        Self {
            client,
            store,
            tx,
            screen: Screen::Series,
            dialing_code: "+91".into(),
            phone_input: String::new(),
            otp_input: String::new(),
            otp_field_code: false,
            otp_hash: String::new(),
            busy: false,
            status: String::new(),
            error: None,
            notice: None,
            spinner_frame: 0,
            series: Vec::new(),
            series_page: 0,
            series_sel: 0,
            series_auto_loaded: false,
            series_exhausted: false,
            series_cursors: vec![None],
            episodes: Vec::new(),
            episodes_all: Vec::new(),
            episodes_page: 0,
            ep_sel: 0,
            episodes_exhausted: false,
            current_series: None,
            player: None,
            playing_title: String::new(),
            is_guest,
            has_session: has_token,
            backend,
            last_detail: None,
            proxy: None,
            proxy_cookie: None,
        }
    }

    /// Silent guest login — the Android app does exactly this on first launch.
    pub fn guest_login(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = "Guest session ban raha hai…".into();
        self.error = None;
        let client = self.client.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = client
                .guest_login()
                .map(|g| (g.token, g.is_guest))
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::GuestDone(r));
        });
    }

    pub fn handle_msg(&mut self, msg: Msg) {
        self.busy = false;
        self.status.clear();
        match msg {
            Msg::GuestDone(Ok((token, is_guest))) => {
                self.client.set_token(token.clone());
                if is_guest {
                    let _ = self.store.save_guest_token(&token);
                } else {
                    let _ = self.store.save_token(&token);
                }
                self.is_guest = is_guest;
                self.has_session = true;
                self.screen = Screen::Series;
                self.notice = Some("Guest mode — free content".into());
            }
            Msg::GuestDone(Err(e)) => {
                self.error = Some(format!("Guest login fail: {}", e));
                self.screen = Screen::Phone;
            }
            Msg::SendOtpDone(Ok(hash)) => {
                self.otp_hash = hash.unwrap_or_default();
                self.screen = Screen::Otp;
                self.otp_input.clear();
                self.notice = Some("OTP bhej diya — SMS check karein".into());
            }
            Msg::SendOtpDone(Err(e)) => self.error = Some(format!("sendOtp fail: {}", e)),
            Msg::VerifyOtpDone(Ok(token)) => {
                self.client.set_token(token.clone());
                if let Err(e) = self.store.save_token(&token) {
                    self.error = Some(format!("Token save fail: {}", e));
                }
                self.is_guest = false;
                self.has_session = true;
                self.reset_browse_state();
                self.screen = Screen::Series;
                self.notice = Some("Login ho gaya".into());
            }
            Msg::VerifyOtpDone(Err(e)) => self.error = Some(format!("verifyOtp fail: {}", e)),
            Msg::SeriesLoaded { page, result } => match result {
                Ok(p) => {
                    // Cursor mila to agli page ka cursor store karo.
                    match p.cursor {
                        Some(c) => {
                            self.series_cursors.truncate(page as usize + 1);
                            self.series_cursors.push(Some(c));
                            self.series_exhausted = false;
                        }
                        None => {
                            self.series_exhausted = true;
                        }
                    }
                    self.series = p.list;
                    self.series_sel = self.series_sel.min(self.series.len().saturating_sub(1));
                }
                Err(e) => {
                    if is_auth_expired(&e) {
                        self.session_expired();
                    } else {
                        self.error = Some(format!("series load fail: {}", e));
                    }
                }
            },
            Msg::EpisodesLoaded { series_id, result } => {
                let matches_current = self
                    .current_series
                    .as_ref()
                    .map(|s| s.id == series_id)
                    .unwrap_or(false);
                if !matches_current {
                    return;
                }
                match result {
                    Ok(list) => {
                        // Server saare episodes ek hi call mein bhejta hai —
                        // hum client-side slice karte hain.
                        self.episodes_all = list;
                        self.apply_episode_slice();
                        self.screen = Screen::Episodes;
                    }
                    Err(e) => {
                        if is_auth_expired(&e) {
                            self.session_expired();
                        } else {
                            self.error = Some(format!("episodes load fail: {}", e));
                        }
                    }
                }
            }
            Msg::EpisodeLoaded { series_id, result } => {
                let matches_current = self
                    .current_series
                    .as_ref()
                    .map(|s| s.id == series_id)
                    .unwrap_or(false);
                if !matches_current {
                    return;
                }
                match result {
                    Ok(detail) => match self.launch_player(detail) {
                        Ok(()) => {}
                        Err(e) => self.error = Some(format!("player start fail: {}", e)),
                    },
                    Err(e) => {
                        if is_auth_expired(&e) {
                            self.session_expired();
                        } else {
                            self.error = Some(e);
                        }
                    }
                }
            }
            Msg::MpvExited => {
                self.player = None;
                self.playing_title.clear();
                self.screen = Screen::Episodes;
                self.notice = Some("Playback band ho gaya".into());
            }
        }
    }

    fn launch_player(&mut self, detail: EpisodeDetail) -> anyhow::Result<()> {
        if detail.episode.is_locked() {
            self.error = Some(
                "Ye episode locked hai — aapke account ke liye server ne access nahi diya".into(),
            );
            return Ok(());
        }
        let uri = detail
            .video_url
            .clone()
            .or_else(|| detail.cookie_plain.clone().filter(|c| c.starts_with("http")));
        let uri = match uri {
            Some(u) => u,
            None => {
                self.error = Some("Stream URL nahi mila response mein".into());
                return Ok(());
            }
        };
        let cookie = detail
            .cookie_plain
            .clone()
            .filter(|c| !c.is_empty() && !c.starts_with("http"));
        let title = format!(
            "{} — EP{}",
            self.current_series
                .as_ref()
                .map(|s| s.title.clone())
                .unwrap_or_default(),
            detail
                .episode
                .number
                .map(|n| n.to_string())
                .unwrap_or_else(|| "?".into())
        );
        let backend = self.backend;

        // External players (phone ka player / mpv-android) custom HTTP headers
        // nahi bhejte — unke liye cookie local proxy ke through jaata hai.
        // mpv backends header khud set kar sakte hain.
        let target = if matches!(backend, Backend::System | Backend::MpvAndroid) {
            self.proxy_url(&uri, cookie.as_deref())?
        } else {
            uri
        };

        let handle = PlayerHandle::spawn(backend, &target, cookie.as_deref(), &title)?;
        self.playing_title = title;
        self.player = Some(handle);
        self.last_detail = Some(detail);
        self.screen = Screen::Playing;
        Ok(())
    }

    /// External player ke liye proxy URL banata hai (cookie inject karne ke liye).
    ///
    /// Proxy App ke saath zinda rehta hai — isliye Termux app band karne par
    /// bhi chal raha video nahi rukega (jab tak Termux open hai).
    fn proxy_url(&mut self, uri: &str, cookie: Option<&str>) -> anyhow::Result<String> {
        let no_proxy = std::env::var("RIGI_TUI_NO_PROXY").is_ok();
        let Some(c) = cookie.filter(|c| !c.is_empty()) else {
            return Ok(uri.to_string());
        };
        if no_proxy {
            return Ok(uri.to_string());
        }
        // Same cookie hai to proxy reuse karo (naya port = naya player URL).
        if self.proxy_cookie.as_deref() != Some(c) {
            self.proxy = None;
            let p = ProxyHandle::start(Some(c.to_string()))?;
            self.proxy = Some(p);
            self.proxy_cookie = Some(c.to_string());
        }
        match &self.proxy {
            Some(p) => Ok(p.url_for(uri)),
            None => Ok(uri.to_string()),
        }
    }

    /// `v` key — same episode doosre backend mein chalata hai.
    pub fn cycle_backend(&mut self) {
        if self.player.is_none() {
            return;
        }
        let next = self.backend.next();
        let Some(detail) = self.last_detail.clone() else {
            return;
        };
        if let Some(p) = self.player.as_mut() {
            p.stop();
        }
        self.player = None;
        self.backend = next;
        self.notice = Some(format!("Backend: {}", next.label()));
        if let Err(e) = self.launch_player(detail) {
            self.error = Some(format!("player start fail: {}", e));
            self.screen = Screen::Episodes;
        }
    }

    pub fn tick(&mut self) {
        self.spinner_frame = self.spinner_frame.wrapping_add(1);
        if self.screen == Screen::Series && !self.has_session && !self.busy {
            self.guest_login();
            return;
        }
        if self.screen == Screen::Series
            && self.series.is_empty()
            && !self.busy
            && !self.series_auto_loaded
        {
            self.load_series(0);
        }
        if self.screen == Screen::Playing {
            let running = self.player.as_mut().map(|p| p.is_running()).unwrap_or(false);
            if !running {
                let _ = self.tx.send(Msg::MpvExited);
            }
        }
    }

    /// Episodes list ka current page — client-side slice.
    ///
    /// Server saare episodes ek hi response mein bhejta hai, isliye network
    /// call sirf ek baar hoti hai aur paging aage client-side hoti hai.
    fn apply_episode_slice(&mut self) {
        let start = self.episodes_page as usize * EPISODES_PAGE_SIZE;
        if start >= self.episodes_all.len() {
            self.episodes = Vec::new();
            self.episodes_exhausted = true;
        } else {
            let end = (start + EPISODES_PAGE_SIZE).min(self.episodes_all.len());
            self.episodes = self.episodes_all[start..end].to_vec();
            self.episodes_exhausted = end >= self.episodes_all.len();
        }
        self.ep_sel = self.ep_sel.min(self.episodes.len().saturating_sub(1));
    }

    pub fn load_series(&mut self, page: u32) {
        if self.busy {
            return;
        }
        self.series_page = page;
        self.series_auto_loaded = true;
        self.busy = true;
        self.status = "Series load ho rahi hain…".into();
        let client = self.client.clone();
        let tx = self.tx.clone();
        // Page ke liye cursor (page 0 ke liye `None`).
        let cursor = self.series_cursors.get(page as usize).cloned().flatten();
        std::thread::spawn(move || {
            let r = client
                .get_series_page(SERIES_PAGE_SIZE as u32, cursor.as_deref())
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::SeriesLoaded { page, result: r });
        });
    }

    /// Episodes load karta hai.
    ///
    /// Pehli baar network call hoti hai (server saare episodes bhejta hai);
    /// aage ke pages sirf client-side slice hain.
    pub fn load_episodes(&mut self, page: u32) {
        if self.busy {
            return;
        }
        let Some(series) = self.current_series.clone() else {
            return;
        };
        self.episodes_page = page;

        if !self.episodes_all.is_empty() {
            self.apply_episode_slice();
            return;
        }

        self.busy = true;
        self.status = "Episodes load ho rahe hain…".into();
        let client = self.client.clone();
        let tx = self.tx.clone();
        let sid = series.id.clone();
        std::thread::spawn(move || {
            let r = client
                .get_series_episodes(&sid)
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::EpisodesLoaded { series_id: sid, result: r });
        });
    }

    pub fn open_episode(&mut self) {
        if self.busy {
            return;
        }
        let Some(series) = self.current_series.clone() else {
            return;
        };
        let Some(ep) = self.episodes.get(self.ep_sel).cloned() else {
            return;
        };
        let num = ep.number.unwrap_or((self.ep_sel + 1) as f64);
        self.busy = true;
        self.status = "Episode data + cookie decrypt ho raha hai…".into();
        let client = self.client.clone();
        let tx = self.tx.clone();
        let sid = series.id.clone();
        std::thread::spawn(move || {
            let r = client
                .get_series_episode(&sid, num, "")
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::EpisodeLoaded { series_id: sid, result: r });
        });
    }

    pub fn logout(&mut self) {
        let _ = self.store.clear_token();
        self.client.clear_token();
        self.reset_browse_state();
        self.error = None;
        self.is_guest = true;
        self.has_session = false;
        self.screen = Screen::Series;
        self.notice = Some("Logout — guest session ban rahi hai".into());
    }

    /// Token expire: try silent guest re-login first (like the app), else fall back to phone login.
    fn session_expired(&mut self) {
        let _ = self.store.clear_token();
        self.client.clear_token();
        self.reset_browse_state();
        self.player = None;
        self.playing_title.clear();
        self.is_guest = true;
        self.has_session = false;
        self.screen = Screen::Series;
        self.notice = Some("Session expire — guest session bana rahe hain…".into());
        self.guest_login();
    }

    /// Series/episode browse state reset (login/logout/session-expire par).
    fn reset_browse_state(&mut self) {
        self.series.clear();
        self.episodes.clear();
        self.episodes_all.clear();
        self.series_cursors = vec![None];
        self.series_auto_loaded = false;
        self.series_exhausted = false;
        self.episodes_exhausted = false;
        self.series_page = 0;
        self.episodes_page = 0;
        self.series_sel = 0;
        self.ep_sel = 0;
        self.current_series = None;
    }
}

pub const SERIES_PAGE_SIZE: usize = 20;
pub const EPISODES_PAGE_SIZE: usize = 50;

fn is_auth_expired(e: &str) -> bool {
    e.contains("Session expire")
}

pub fn phone_with_code(code: &str, number: &str) -> String {
    let code = code.trim();
    let code = if code.starts_with('+') {
        code.to_string()
    } else {
        format!("+{}", code)
    };
    format!("{}{}", code, number.trim())
}

pub fn is_valid_phone(number: &str) -> bool {
    let digits: String = number.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.len() >= 10
}
