//! `--selftest` — network/login/parsing check bina TUI ke.
//!
//! Ye Termux par troubleshooting ke liye hai: user sirf output paste karta hai,
//! humein guess karne ki zaroorat nahi padti.

use crate::api::RigiClient;
use crate::player;
use crate::store::Store;
use serde_json::json;

struct Check {
    name: &'static str,
    ok: bool,
    detail: String,
}

pub fn run(as_json: bool) -> i32 {
    let mut checks: Vec<Check> = Vec::new();

    // --- player environment ---
    let android = player::is_android();
    let termux = player::is_termux();
    let mpv = player::find_mpv();
    let am = player::find_am();
    let backend = player::default_backend();

    checks.push(Check {
        name: "environment",
        ok: true,
        detail: format!(
            "android={} termux={} mpv={} am={} default_player={}",
            android,
            termux,
            mpv.is_some(),
            am.is_some(),
            backend.label()
        ),
    });

    // --- guest login ---
    let store = match Store::new() {
        Ok(s) => s,
        Err(e) => {
            checks.push(Check {
                name: "store",
                ok: false,
                detail: format!("store fail: {}", e),
            });
            return report(&checks, as_json);
        }
    };
    let device_id = store.device_id();
    let client = RigiClient::new(device_id, None);

    let guest = match client.guest_login() {
        Ok(g) => {
            checks.push(Check {
                name: "guest_login",
                ok: true,
                detail: format!("token mila, is_guest={}", g.is_guest),
            });
            Some(g.token)
        }
        Err(e) => {
            checks.push(Check {
                name: "guest_login",
                ok: false,
                detail: format!("fail: {}", e),
            });
            None
        }
    };

    let token = match guest {
        Some(t) => t,
        None => return report(&checks, as_json),
    };
    client.set_token(token);

    // --- series list + pagination probe ---
    let p0 = client.get_series_page(20, None);
    match &p0 {
        Ok(page) => checks.push(Check {
            name: "series_page0",
            ok: true,
            detail: format!(
                "{} series, pehla: {}, cursor={}",
                page.list.len(),
                page.list.first().map(|s| s.title.clone()).unwrap_or_default(),
                page.cursor.is_some()
            ),
        }),
        Err(e) => checks.push(Check {
            name: "series_page0",
            ok: false,
            detail: format!("fail: {}", e),
        }),
    }

    // Page 1 cursor se load hoti hai (page-number se nahi).
    let p1 = match &p0 {
        Ok(page) => match page.cursor.as_deref() {
            Some(c) => client.get_series_page(20, Some(c)),
            None => Err(anyhow::anyhow!("page 0 par cursor nahi mila")),
        },
        Err(_) => Err(anyhow::anyhow!("page 0 fail — page 1 skip")),
    };
    match (&p0, &p1) {
        (Ok(a), Ok(b)) => {
            let same = a.list.first().map(|s| s.title.clone()) == b.list.first().map(|s| s.title.clone());
            checks.push(Check {
                name: "pagination",
                ok: !same,
                detail: if same {
                    "cursor ignore ho raha hai — page 0 aur 1 same".to_string()
                } else {
                    format!(
                        "page 0: {:?} → page 1: {:?}",
                        a.list.first().map(|s| s.title.as_str()).unwrap_or("-"),
                        b.list.first().map(|s| s.title.as_str()).unwrap_or("-")
                    )
                },
            });
        }
        (Ok(_), Err(e)) => checks.push(Check {
            name: "pagination",
            ok: false,
            detail: format!("page 1 fail: {}", e),
        }),
        _ => {}
    }

    // --- episodes + detail ---
    if let Ok(page) = &p0 {
        if let Some(first) = page.list.first() {
            match client.get_series_episodes(&first.id) {
                Ok(eps) => {
                    let locked = eps.iter().filter(|e| e.is_locked()).count();
                    checks.push(Check {
                        name: "episodes",
                        ok: true,
                        detail: format!("{} episodes, {} locked", eps.len(), locked),
                    });
                    // detail of episode 1
                    let num = eps.first().and_then(|e| e.number).unwrap_or(1.0);
                    match client.get_series_episode(&first.id, num, "") {
                        Ok(d) => checks.push(Check {
                            name: "episode_detail",
                            ok: true,
                            detail: format!(
                                "EP{} unlocked={} video_url={} cookie={}",
                                num,
                                !d.episode.is_locked(),
                                d.video_url.is_some(),
                                d.cookie_plain.is_some()
                            ),
                        }),
                        Err(e) => checks.push(Check {
                            name: "episode_detail",
                            ok: false,
                            detail: format!("fail: {}", e),
                        }),
                    }
                }
                Err(e) => checks.push(Check {
                    name: "episodes",
                    ok: false,
                    detail: format!("fail: {}", e),
                }),
            }
        }
    }

    report(&checks, as_json)
}

fn report(checks: &[Check], as_json: bool) -> i32 {
    let all_ok = checks.iter().all(|c| c.ok);
    if as_json {
        let arr: Vec<_> = checks
            .iter()
            .map(|c| json!({"name": c.name, "ok": c.ok, "detail": c.detail}))
            .collect();
        let out = json!({"ok": all_ok, "checks": arr});
        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    } else {
        println!("rigi-tui selftest");
        println!("-------------");
        for c in checks {
            println!("[{}] {:<16} {}", if c.ok { "OK  " } else { "FAIL" }, c.name, c.detail);
        }
        println!("-------------");
        println!("Result: {}", if all_ok { "ALL OK" } else { "Kuch fail hua" });
    }
    if all_ok {
        0
    } else {
        1
    }
}
