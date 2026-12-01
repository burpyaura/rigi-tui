use crate::app::{App, Screen};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};
use ratatui::Frame;

fn spinner(frame: usize) -> &'static str {
    const S: [&str; 4] = ["|", "/", "-", "\\"];
    S[frame % 4]
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(1),
        Constraint::Length(4),
    ])
    .split(f.area());

    let title = Line::from(vec![
        Span::styled(" Rigi TV ", Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw("  "),
        Span::styled(
            match app.screen {
                Screen::Phone => "Login",
                Screen::Otp => "OTP Verify",
                Screen::Series => "Series",
                Screen::Episodes => "Episodes",
                Screen::Playing => "Playing",
            },
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        ),
    ]);
    f.render_widget(
        Paragraph::new(title).block(Block::default().borders(Borders::ALL)),
        chunks[0],
    );

    match app.screen {
        Screen::Phone => draw_phone(f, app, chunks[1]),
        Screen::Otp => draw_otp(f, app, chunks[1]),
        Screen::Series => draw_series(f, app, chunks[1]),
        Screen::Episodes => draw_episodes(f, app, chunks[1]),
        Screen::Playing => draw_playing(f, app, chunks[1]),
    }

    let footer_lines = footer(app);
    f.render_widget(
        Paragraph::new(footer_lines).block(Block::default().borders(Borders::ALL)),
        chunks[2],
    );
}

fn status_line(app: &App) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    if app.busy {
        spans.push(Span::styled(
            format!(" {} ", spinner(app.spinner_frame)),
            Style::default().fg(Color::Yellow),
        ));
        spans.push(Span::raw(app.status.clone()));
    } else if let Some(e) = &app.error {
        spans.push(Span::styled(format!(" ! {}", e), Style::default().fg(Color::Red)));
    } else if let Some(n) = &app.notice {
        spans.push(Span::styled(format!(" ✓ {}", n), Style::default().fg(Color::Green)));
    }
    Line::from(spans)
}

/// Footer do lines: pehli status/error, doosri key hints.
/// (Pehle dono mix ho jaati thi aur key-hints kabhi render nahi hoti thi.)
fn footer(app: &App) -> Vec<Line<'static>> {
    let status = status_line(app);
    let hints = match app.screen {
        Screen::Phone => "Tab: field switch · Enter: OTP bhejo · Esc: back · Ctrl+C: quit",
        Screen::Otp => "Enter: verify · r: resend · Esc: back",
        Screen::Series => "↑↓: move · Enter: episodes · n/b: page · r: reload · p: phone login · l: guest · q: quit",
        Screen::Episodes => "↑↓: move · Enter: play · n/b: page · r: reload · Esc: back",
        Screen::Playing => "v: switch player · q: wapas",
    };
    vec![
        Line::from(status.spans),
        Line::from(Span::styled(hints, Style::default().fg(Color::DarkGray))),
    ]
}

fn draw_phone(f: &mut Frame, app: &mut App, area: Rect) {
    let code_style = if app.otp_field_code {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let num_style = if app.otp_field_code {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default().fg(Color::Cyan)
    };
    let text = vec![
        Line::from(""),
        Line::from(Span::raw("Apna phone number daalein (jaise official app mein hota hai):")),
        Line::from(""),
        Line::from(vec![
            Span::styled(" Dialing code: ", Style::default()),
            Span::styled(format!("[ {} ]", app.dialing_code), code_style),
            Span::raw("  Number: "),
            Span::styled(format!("[ {} ]", app.phone_input), num_style),
            Span::raw("_"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Server aapke number pe OTP bhejega.",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    f.render_widget(
        Paragraph::new(text).block(Block::default().borders(Borders::ALL).title("Login")),
        centered(area, 70, 9),
    );
}

fn draw_otp(f: &mut Frame, app: &mut App, area: Rect) {
    let dots: String = app.otp_input.chars().map(|_| '●').collect();
    let text = vec![
        Line::from(""),
        Line::from(format!("{} par OTP bheja gaya hai.", app.dialing_code)),
        Line::from(""),
        Line::from(vec![
            Span::raw(" OTP: "),
            Span::styled(dots, Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
            Span::raw("_"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "6 digit code enter karein · r = resend",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    f.render_widget(
        Paragraph::new(text).block(Block::default().borders(Borders::ALL).title("OTP")),
        centered(area, 60, 9),
    );
}

fn draw_series(f: &mut Frame, app: &mut App, area: Rect) {
    let items: Vec<ListItem> = app
        .series
        .iter()
        .map(|s| {
            let sub = s
                .total_episodes
                .map(|n| format!(" · {} episodes", n as i64))
                .unwrap_or_default();
            ListItem::new(Line::from(vec![
                Span::styled(s.title.clone(), Style::default().add_modifier(Modifier::BOLD)),
                Span::styled(sub, Style::default().fg(Color::DarkGray)),
            ]))
        })
        .collect();
    let mut ls = ListState::default();
    if !app.series.is_empty() {
        ls.select(Some(app.series_sel.min(app.series.len() - 1)));
    }
    let title = if app.busy {
        format!("Series {} {}", spinner(app.spinner_frame), app.status)
    } else if app.is_guest {
        format!("Series (Guest) — page {}", app.series_page + 1)
    } else {
        format!("Series — page {}", app.series_page + 1)
    };
    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title))
        .highlight_style(Style::default().bg(Color::DarkGray).fg(Color::White))
        .highlight_symbol("> ");
    f.render_stateful_widget(list, area, &mut ls);
}
fn draw_episodes(f: &mut Frame, app: &mut App, area: Rect) {
    let stitle = app
        .current_series
        .as_ref()
        .map(|s| s.title.clone())
        .unwrap_or_default();
    let items: Vec<ListItem> = app
        .episodes
        .iter()
        .map(|e| {
            let num = e
                .number
                .map(|n| format!("EP{} ", n as i64))
                .unwrap_or_default();
            let (badge, style) = if e.is_locked() {
                ("🔒 ", Style::default().fg(Color::Yellow))
            } else {
                ("▶ ", Style::default().fg(Color::Green))
            };
            ListItem::new(Line::from(vec![
                Span::styled(num, Style::default().fg(Color::Cyan)),
                Span::styled(
                    e.title.clone(),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(badge, style),
            ]))
        })
        .collect();
    let mut ls = ListState::default();
    if !app.episodes.is_empty() {
        ls.select(Some(app.ep_sel.min(app.episodes.len() - 1)));
    }
    let title = if app.busy {
        format!("{} — {} {}", stitle, spinner(app.spinner_frame), app.status)
    } else {
        format!("{} — episodes", stitle)
    };
    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title))
        .highlight_style(Style::default().bg(Color::DarkGray).fg(Color::White))
        .highlight_symbol("> ");
    f.render_stateful_widget(list, area, &mut ls);
}

fn draw_playing(f: &mut Frame, app: &mut App, area: Rect) {
    let backend_line = format!("Player: {}", app.backend.label());
    let external = app.player.as_ref().map(|p| p.is_external()).unwrap_or(false);
    let hint = if app.backend == crate::player::Backend::Mpv && crate::player::is_android() {
        "Termux ka mpv build video output ke bina banta hai — sirf audio chalega.\n\
         `v` dabao aur system player ya mpv-android try karo."
    } else if app.backend == crate::player::Backend::X11 && crate::player::is_android() {
        "Termux:X11 + mpv-x chahiye (`pkg install x11-repo`).\n\
         `v` dabao aur system player try karo."
    } else if external {
        "Phone ka player khul chuka hai — wapas aakar `q` dabao.\n\
         `v` se player badal sakte ho."
    } else {
        "Playback chal raha hai. `v` se player badal sakte ho, `q` se wapas."
    };
    let text = vec![
        Line::from(""),
        Line::from(Span::styled(
            "▶ Playing",
            Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::raw(app.playing_title.clone())),
        Line::from(Span::styled(
            backend_line,
            Style::default().fg(Color::Cyan),
        )),
        Line::from(""),
        Line::from(Span::styled(hint, Style::default().fg(Color::DarkGray))),
    ];
    f.render_widget(
        Paragraph::new(text).alignment(Alignment::Center).block(
            Block::default()
                .borders(Borders::ALL)
                .title("Player"),
        ),
        centered(area, 64, 12),
    );
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect {
        x,
        y,
        width: w.min(area.width),
        height: h.min(area.height),
    }
}
