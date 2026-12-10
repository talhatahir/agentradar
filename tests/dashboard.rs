//! The dashboard drawn in memory on `TestBackend`: no terminal, no files,
//! no programs. Data comes from `demo::snapshot` or is built by hand.

use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;

use agentradar::app::{Action, App};
use agentradar::config::{Settings, Theme};
use agentradar::model::{AgentEntry, Session, Status};
use agentradar::poller::{Schedule, Update};
use agentradar::{demo, ui};

const NOW: u64 = 1_700_003_900;

/// The demo, with the session list read three seconds ago.
fn demo_update() -> Update {
    Update {
        snapshot: demo::snapshot(NOW),
        health: demo::health(NOW - 3),
    }
}

fn demo_app() -> App {
    let mut app = App::new(Schedule::fixed());
    app.apply(demo_update());
    app
}

/// The demo with its second row, demo-shop-a1, selected.
fn demo_app_second_row() -> App {
    let mut app = demo_app();
    press(&mut app, KeyCode::Char('j'));
    app
}

fn press(app: &mut App, code: KeyCode) -> Action {
    app.on_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn buffer(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| ui::draw(frame, app, NOW)).unwrap();
    terminal.backend().buffer().clone()
}

/// Draw `app` on a screen of the given size and return its lines, with
/// trailing blanks cut.
fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let buffer = buffer(app, width, height);
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|line| line.contains(text))
}

fn table_header(lines: &[String]) -> String {
    lines
        .iter()
        .find(|line| line.starts_with("Status") && line.contains("Name"))
        .cloned()
        .unwrap_or_else(|| panic!("no table header:\n{}", lines.join("\n")))
}

// The demo at 110 columns by 24 rows, the second row selected. Every
// column fits, and the context bars get the three cells left over. The
// panel, with its one token line, fits with rows to spare and
// still leaves the table room for every session: the picture in the
// README.
const GOLDEN_110X24: &str = "\
agentradar  7 sessions: 1 waiting, 1 done, 2 busy, 2 idle, 1 other                             Claude Max plan
Current usage ████░░░░░░░░ 35% ⇣31%   Weekly usage (all models) ███░░░░░░░░░ 26% ⇡8%

Status     Name              Folder     Worktree   Branch         Model            Context  Tokens   Mem   CPU
▲ waiting  demo-shop-b2      demo-shop  login-fix  feature/login  Demo Small  ██░░░░░░ 31%     62k  280M    0%
           └ waiting: permission prompt
● busy     demo-shop-a1      demo-shop  main       main           Demo Large  █░░░░░░░ 12%    121k  312M  412%
○ idle     demo-api-nightly  demo-api   -          -              -                      -       -  190M    0%
○ idle     demo-docs-c3      demo-docs  -          -              -                      -       -  150M    0%
✓ done     demo-web-e5       demo-web   main       fix/header     Demo Large  █████░░░ 64%    128k  240M    0%
           └ finished 4m ago · worked 6m · +128 −14

┌ demo-shop-a1 · busy · Demo Large ──────────────────────────────────────────────────────────────────────────┐
│ context    ████░░░░░░░░░░░░░░░░░░░░░░░░░░ 12%   121k of 1.0M                                               │
│ tokens     input 400 · output 800 · cache write 1.6k · cache read 118k                                     │
│ edits      +312 −87                                                                                        │
│ history    ▁▁▂▂▃▃▄▅▆▆▇█  context since the dashboard started                                               │
│ running    cargo test --release · 8s                                                                       │
│ processes  node --inspect server.js 312M · vite --port 5173 96M · +2 more                                  │
│ ports      5173 vite · 9229 node                                                                           │
│ 9.1.0 · open 1h 5m · worked 30m                                                                            │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
orphan ports: 8080 python3, left by demo-api-old (ended 4m ago)
x stop   d detail   t theme   b bell on   r refresh   ? help   q quit            list read 3s ago · 5 payloads
";

#[test]
fn the_demo_at_110_by_24_is_exactly_this() {
    let lines = screen(&mut demo_app_second_row(), 110, 24);
    let expected: Vec<&str> = GOLDEN_110X24.lines().collect();
    assert_eq!(lines, expected, "\n{}", lines.join("\n"));
}

// Two rows taller, the last two sessions fit too.
const GOLDEN_110X26: &str = "\
agentradar  7 sessions: 1 waiting, 1 done, 2 busy, 2 idle, 1 other                             Claude Max plan
Current usage ████░░░░░░░░ 35% ⇣31%   Weekly usage (all models) ███░░░░░░░░░ 26% ⇡8%

Status     Name              Folder     Worktree   Branch         Model            Context  Tokens   Mem   CPU
▲ waiting  demo-shop-b2      demo-shop  login-fix  feature/login  Demo Small  ██░░░░░░ 31%     62k  280M    0%
           └ waiting: permission prompt
● busy     demo-shop-a1      demo-shop  main       main           Demo Large  █░░░░░░░ 12%    121k  312M  412%
○ idle     demo-api-nightly  demo-api   -          -              -                      -       -  190M    0%
○ idle     demo-docs-c3      demo-docs  -          -              -                      -       -  150M    0%
✓ done     demo-web-e5       demo-web   main       fix/header     Demo Large  █████░░░ 64%    128k  240M    0%
           └ finished 4m ago · worked 6m · +128 −14
● busy     demo-ml-f6        demo-ml    main       experiment     Demo Large  ███████░ 87%    174k  260M  105%
? paused   demo-ops-g7       demo-ops   -          -              -                      -       -  120M    2%

┌ demo-shop-a1 · busy · Demo Large ──────────────────────────────────────────────────────────────────────────┐
│ context    ████░░░░░░░░░░░░░░░░░░░░░░░░░░ 12%   121k of 1.0M                                               │
│ tokens     input 400 · output 800 · cache write 1.6k · cache read 118k                                     │
│ edits      +312 −87                                                                                        │
│ history    ▁▁▂▂▃▃▄▅▆▆▇█  context since the dashboard started                                               │
│ running    cargo test --release · 8s                                                                       │
│ processes  node --inspect server.js 312M · vite --port 5173 96M · +2 more                                  │
│ ports      5173 vite · 9229 node                                                                           │
│ 9.1.0 · open 1h 5m · worked 30m                                                                            │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
orphan ports: 8080 python3, left by demo-api-old (ended 4m ago)
x stop   d detail   t theme   b bell on   r refresh   ? help   q quit            list read 3s ago · 5 payloads
";

#[test]
fn the_demo_at_110_by_26_is_exactly_this() {
    let lines = screen(&mut demo_app_second_row(), 110, 26);
    let expected: Vec<&str> = GOLDEN_110X26.lines().collect();
    assert_eq!(lines, expected, "\n{}", lines.join("\n"));
}

#[test]
fn a_wide_demo_shows_every_line_of_the_picture() {
    let lines = screen(&mut demo_app_second_row(), 130, 27);
    let text = lines.join("\n");
    for expected in [
        "agentradar  7 sessions: 1 waiting, 1 done, 2 busy, 2 idle, 1 other",
        "Status     Name              Folder     Worktree   Branch         Model              Context  Tokens   Mem   CPU  Ports",
        "▲ waiting  demo-shop-b2      demo-shop  login-fix  feature/login  Demo Small  ███░░░░░░░ 31%     62k  280M    0%  -",
        "           └ waiting: permission prompt",
        "● busy     demo-shop-a1      demo-shop  main       main           Demo Large  █░░░░░░░░░ 12%    121k  312M  412%  5173 9229",
        "○ idle     demo-api-nightly  demo-api   -          -              -                        -       -  190M    0%  -",
        "○ idle     demo-docs-c3      demo-docs  -          -              -                        -       -  150M    0%  -",
        "✓ done     demo-web-e5       demo-web   main       fix/header     Demo Large  ██████░░░░ 64%    128k  240M    0%  -",
        "● busy     demo-ml-f6        demo-ml    main       experiment     Demo Large  █████████░ 87%    174k  260M  105%  8888",
        "┌ demo-shop-a1 · busy · Demo Large ─",
        "│ context    ████░░░░░░░░░░░░░░░░░░░░░░░░░░ 12%   121k of 1.0M ",
        "│ tokens     input 400 · output 800 · cache write 1.6k · cache read 118k ",
        "│ history    ▁▁▂▂▃▃▄▅▆▆▇█  context since the dashboard started ",
        "│ edits      +312 −87 ",
        "│ 9.1.0 · open 1h 5m · worked 30m ",
        "│ running    cargo test --release · 8s ",
        "│ processes  node --inspect server.js 312M · vite --port 5173 96M · esbuild --service=0.25.0 --ping 24M ",
        "│ ports      5173 vite · 9229 node ",
        "└──",
        "orphan ports: 8080 python3, left by demo-api-old (ended 4m ago)",
        "x stop   d detail   t theme   b bell on   r refresh   ? help   q quit",
        "list read 3s ago · 5 payloads",
        "Current usage ████░░░░░░░░ 35% ⇣31%  resets in 1h 41m   \
         Weekly usage (all models) ███░░░░░░░░░ 26% ⇡8%  resets in 5d 17h",
    ] {
        assert!(text.contains(expected), "missing {expected:?}:\n{text}");
    }
    // In the picture's order.
    let order = [
        "agentradar",
        "Current usage ███",
        "Status ",
        "▲ waiting",
        "           └ waiting: permission prompt",
        "● busy",
        "○ idle     demo-api-nightly",
        "○ idle     demo-docs-c3",
        "✓ done     demo-web-e5",
        "           └ finished 4m ago · worked 6m · +128 −14",
        "● busy     demo-ml-f6",
        "? paused   demo-ops-g7",
        "┌ demo-shop-a1",
        "│ context",
        "│ tokens     input",
        "│ edits",
        "│ history",
        "│ running",
        "│ processes",
        "│ ports",
        "│ 9.1.0",
        "└",
        "orphan ports",
        "x stop",
    ];
    let rows: Vec<usize> = order
        .iter()
        .map(|start| {
            lines
                .iter()
                .position(|line| line.starts_with(start))
                .unwrap_or_else(|| panic!("no line starting {start:?}:\n{text}"))
        })
        .collect();
    assert!(rows.windows(2).all(|w| w[0] < w[1]), "{rows:?}\n{text}");
    assert_eq!(rows[rows.len() - 1], 26, "the footer is the last row");
}

#[test]
fn narrower_screens_keep_what_matters() {
    let mut app = demo_app_second_row();

    let lines = screen(&mut app, 80, 24);
    let text = lines.join("\n");
    assert!(!has(&lines, "read 12s ago"), "{text}");
    assert!(!has(&lines, "resets in"), "{text}");
    assert!(
        has(
            &lines,
            "5h ███████░░░░░░░░░░░░░ 35% ⇣31%   7d █████░░░░░░░░░░░░░░░ 26% ⇡8%"
        ),
        "{text}"
    );
    assert_eq!(
        table_header(&lines),
        "Status     Name              Folder     Model              Context  Tokens   CPU"
    );
    assert!(has(&lines, "│ ports      5173 vite · 9229 node"), "{text}");
    assert!(has(&lines, "orphan ports: 8080 python3"), "{text}");
    // With fewer keys there is room for how fresh the list is.
    assert_eq!(
        lines[23],
        "x stop   d detail   b bell on   ? help   q quit    list read 3s ago · 5 payloads",
        "{text}"
    );

    let lines = screen(&mut app, 60, 24);
    let text = lines.join("\n");
    assert_eq!(
        table_header(&lines),
        "Status     Name              Folder     Model        Context"
    );
    assert!(
        has(
            &lines,
            "│ processes  node --inspect server.js 312M · +3 more"
        ),
        "{text}"
    );
    assert_eq!(
        lines[0], "agentradar  7 sessions: 1 waiting, 1 done, 2 busy, 2 idle",
        "a count or label that does not fit whole is left out"
    );
    assert!(
        has(
            &lines,
            "orphan ports: 8080 python3, left by demo-api-old (ended 4m …"
        ),
        "{text}"
    );
    assert_eq!(
        lines[23], "x stop   d detail   t theme   b bell on   ? help   q quit",
        "{text}"
    );

    let lines = screen(&mut app, 40, 24);
    let text = lines.join("\n");
    assert_eq!(
        table_header(&lines),
        "Status     Name                  Context"
    );
    assert!(
        has(&lines, "5h ████░░░░░░░ 35%   7d ███░░░░░░░░ 26%"),
        "{text}"
    );
    assert!(
        has(&lines, "│ processes  node --inspect… · +3 more"),
        "{text}"
    );
    assert_eq!(lines[23], "x stop   d detail   ? help   q quit", "{text}");
    for lines in [
        screen(&mut app, 80, 24),
        screen(&mut app, 60, 24),
        screen(&mut app, 40, 24),
    ] {
        assert_eq!(lines.len(), 24);
    }
}

#[test]
fn shorter_screens_drop_from_the_end_of_the_priority_list() {
    let mut app = demo_app_second_row();

    // 24 rows: everything.
    let lines = screen(&mut app, 110, 24);
    assert!(has(&lines, "┌ demo-shop-a1"));
    assert!(has(&lines, "orphan ports"));

    // 12 rows: no room for the panel; the rest stays.
    let lines = screen(&mut app, 110, 12);
    let text = lines.join("\n");
    assert!(!has(&lines, "┌"), "{text}");
    assert!(lines[0].starts_with("agentradar"), "{text}");
    assert!(lines[1].starts_with("Current usage ███"), "{text}");
    assert!(has(&lines, "demo-docs-c3"), "every session shows:\n{text}");
    assert!(lines[10].starts_with("orphan ports"), "{text}");
    assert!(lines[11].contains("? help"), "{text}");

    // 6 rows: the title, the table header with three rows, and the
    // footer: the waiting session and its reason, then the selected one.
    // Quota, orphan line and panel are gone.
    let lines = screen(&mut app, 110, 6);
    let text = lines.join("\n");
    assert!(lines[0].starts_with("agentradar"), "{text}");
    assert!(lines[1].starts_with("Status"), "{text}");
    assert!(lines[2].starts_with("▲ waiting  demo-shop-b2"), "{text}");
    assert_eq!(
        lines[3], "           └ waiting: permission prompt",
        "{text}"
    );
    assert!(lines[4].starts_with("● busy     demo-shop-a1"), "{text}");
    assert!(
        has(&lines, "demo-shop-a1"),
        "the selected row stays in view:\n{text}"
    );
    assert!(lines[5].contains("? help"), "{text}");
    assert!(!has(&lines, "usage"), "{text}");
    assert!(!has(&lines, "orphan"), "{text}");

    // 3 rows: the title and the table come before the footer.
    let lines = screen(&mut app, 110, 3);
    assert!(lines[0].starts_with("agentradar"));
    assert!(lines[1].starts_with("Status"));
    assert!(!has(&lines, "q quit"));
}

#[test]
fn notices_come_before_the_quota_bars() {
    let mut update = demo_update();
    update.health.agents_error = Some("the agent CLI (`claude`) was not found".to_string());
    let mut app = App::new(Schedule::fixed());
    app.apply(update);
    // Title, table (4), footer, the notice: no row left for the bars.
    let lines = screen(&mut app, 110, 7);
    let text = lines.join("\n");
    assert!(has(&lines, "session list: the agent CLI"), "{text}");
    assert!(!has(&lines, "usage"), "{text}");
    let lines = screen(&mut app, 110, 8);
    let text = lines.join("\n");
    assert!(has(&lines, "Current usage"), "{text}");
}

fn many_sessions(n: u32) -> Update {
    let mut snapshot = demo::snapshot(NOW);
    let template = snapshot.sessions[3].clone();
    snapshot.sessions = (0..n)
        .map(|i| Session {
            entry: AgentEntry {
                session_id: Some(format!("00000000-0000-4000-8000-{i:012}")),
                name: Some(format!("demo-many-{i}")),
                ..template.entry.clone()
            },
            status: Status::Idle,
            ..template.clone()
        })
        .collect();
    Update {
        snapshot,
        health: demo::health(NOW),
    }
}

#[test]
fn many_sessions_keep_the_footer_and_the_panel() {
    let mut app = App::new(Schedule::fixed());
    app.apply(many_sessions(30));
    let lines = screen(&mut app, 110, 24);
    let text = lines.join("\n");
    assert!(lines[23].contains("? help"), "{text}");
    assert!(has(&lines, "┌ demo-many-0"), "{text}");
    assert!(lines[22].starts_with("orphan ports"), "{text}");
    // Title, quota, blank, then the table down to the panel.
    let rows = lines.iter().filter(|l| l.contains("demo-many-")).count();
    assert!(rows >= 4, "{text}");

    // The selection scrolls into view.
    press(&mut app, KeyCode::Char('G'));
    let lines = screen(&mut app, 110, 24);
    assert!(has(&lines, "○ idle  demo-many-29"), "{}", lines.join("\n"));
    assert!(has(&lines, "┌ demo-many-29"), "{}", lines.join("\n"));
}

#[test]
fn no_size_panics() {
    let mut sizes: Vec<(u16, u16)> = (1..=30)
        .flat_map(|w| (1..=10).map(move |h| (w, h)))
        .collect();
    sizes.extend([
        (0, 0),
        (0, 5),
        (5, 0),
        (40, 12),
        (59, 17),
        (80, 24),
        (110, 6),
        (110, 24),
        (125, 30),
        (200, 60),
        (300, 3),
        (2, 100),
    ]);
    // Tall and narrow, so the detail panel is drawn at every width.
    sizes.extend((1..=30).map(|w| (w, 40)));
    sizes.extend((11..=40).flat_map(|h| [(5, h), (17, h), (45, h)]));
    let updates = [Some(demo_update()), Some(many_sessions(30)), None];
    for (update, theme) in updates
        .into_iter()
        .flat_map(|u| [(u.clone(), Theme::Terminal), (u, Theme::Standard)])
    {
        for detail in [true, false] {
            for help in [false, true] {
                let settings = Settings {
                    theme,
                    ..Settings::default()
                };
                let mut app = App::new(Schedule::fixed()).with_settings(settings);
                if let Some(update) = update.clone() {
                    app.apply(update);
                }
                press(&mut app, KeyCode::Char('j'));
                app.show_detail = detail;
                app.show_help = help;
                for &(width, height) in &sizes {
                    let lines = screen(&mut app, width, height);
                    if !detail || help || height < 40 || update.is_none() {
                        continue;
                    }
                    // The panel really is drawn on the tall screens.
                    assert!(
                        lines.iter().any(|l| l.starts_with('┌')),
                        "{width}x{height}:\n{}",
                        lines.join("\n")
                    );
                }
            }
        }
    }
}

#[test]
fn no_size_panics_with_the_waiting_session_selected() {
    for theme in [Theme::Terminal, Theme::Standard] {
        let settings = Settings {
            theme,
            ..Settings::default()
        };
        let mut app = App::new(Schedule::fixed()).with_settings(settings);
        app.apply(demo_update());
        assert_eq!(app.selected_session().unwrap().status, Status::Waiting);
        for width in 0..=60 {
            for height in 0..=30 {
                let lines = screen(&mut app, width, height);
                // Whenever the table has rows, the selected session is in
                // view.
                if width >= 30 && height >= 3 {
                    assert!(
                        has(&lines, "demo-shop-b2"),
                        "{width}x{height}:\n{}",
                        lines.join("\n")
                    );
                }
            }
        }
    }
}

#[test]
fn moving_past_the_waiting_reason_selects_the_next_session() {
    let mut app = demo_app();
    let lines = screen(&mut app, 110, 26);
    assert!(has(&lines, "┌ demo-shop-b2 · waiting: permission prompt"));
    press(&mut app, KeyCode::Char('j'));
    let lines = screen(&mut app, 110, 26);
    assert!(has(&lines, "┌ demo-shop-a1 · busy"), "{}", lines.join("\n"));
    press(&mut app, KeyCode::Char('j'));
    let lines = screen(&mut app, 110, 26);
    assert!(
        has(&lines, "┌ demo-api-nightly · idle"),
        "{}",
        lines.join("\n")
    );
    press(&mut app, KeyCode::Char('g'));
    let lines = screen(&mut app, 110, 26);
    assert!(has(&lines, "┌ demo-shop-b2"), "{}", lines.join("\n"));
}

#[test]
fn switched_off_panels_are_not_drawn() {
    let mut settings = Settings::default();
    settings.panels.quota = false;
    settings.panels.ports = false;
    settings.panels.detail = false;
    let mut app = App::new(Schedule::fixed()).with_settings(settings);
    app.apply(demo_update());
    let lines = screen(&mut app, 130, 24);
    let text = lines.join("\n");
    assert!(!has(&lines, "5h "), "{text}");
    assert!(!has(&lines, "quota"), "{text}");
    assert!(!has(&lines, "orphan"), "{text}");
    assert!(!has(&lines, "┌"), "{text}");
    assert!(
        lines[1].is_empty(),
        "the header is as short as before:\n{text}"
    );
    assert!(lines[2].starts_with("Status"), "{text}");

    // `d` brings the panel back; the ports line stays off.
    press(&mut app, KeyCode::Char('d'));
    let lines = screen(&mut app, 130, 24);
    let text = lines.join("\n");
    assert!(has(&lines, "┌ demo-shop-b2"), "{text}");
    assert!(!has(&lines, "│ ports"), "{text}");
}

#[test]
fn no_quota_keeps_the_header_short() {
    let mut update = demo_update();
    update.snapshot.quota = None;
    let mut app = App::new(Schedule::fixed());
    app.apply(update);
    let lines = screen(&mut app, 110, 24);
    assert!(lines[1].is_empty(), "{}", lines.join("\n"));
    assert!(lines[2].starts_with("Status"), "{}", lines.join("\n"));
}

#[test]
fn several_orphans_are_cut_to_the_width() {
    let mut update = demo_update();
    let first = update.snapshot.orphan_ports[0].clone();
    for port in [3000, 3001, 3002] {
        update
            .snapshot
            .orphan_ports
            .push(agentradar::model::OrphanPort {
                port,
                session_name: format!("demo-old-{port}"),
                ..first.clone()
            });
    }
    let mut app = App::new(Schedule::fixed());
    app.apply(update);
    let lines = screen(&mut app, 130, 24);
    let line = lines
        .iter()
        .find(|l| l.starts_with("orphan ports"))
        .unwrap();
    assert_eq!(
        line,
        "orphan ports: 8080 python3, left by demo-api-old (ended 4m ago); \
         3000 python3, left by demo-old-3000 (ended 4m ago); +2 more"
    );
}

#[test]
fn help_lists_the_new_keys_and_fits_80_by_24() {
    let mut app = demo_app();
    press(&mut app, KeyCode::Char('?'));
    let text = screen(&mut app, 80, 24).join("\n");
    for expected in [
        "d     show or hide the detail panel",
        "Enter go to the session's tab",
        "x     stop the selected session (Enter to confirm)",
        "X     ports left by ended sessions: stop one or all",
        "t     choose a theme",
        "Esc   quit",
        "worktree: main, or the name of a linked git worktree.",
    ] {
        assert!(text.contains(expected), "missing {expected:?}:\n{text}");
    }
}

#[test]
fn the_help_fits_80_by_24_under_either_schedule() {
    use std::time::Duration;
    for schedule in [
        Schedule::fixed(),
        Schedule::Adaptive {
            baseline: Duration::from_secs(10),
            gap: Duration::from_secs(2),
        },
    ] {
        let mut app = App::new(schedule);
        app.apply(demo_update());
        press(&mut app, KeyCode::Char('?'));
        let lines = screen(&mut app, 80, 24);
        let text = lines.join("\n");
        let top = lines.iter().position(|l| l.contains("┌ help ")).unwrap();
        let bottom = lines
            .iter()
            .rposition(|l| l.contains('└'))
            .unwrap_or_else(|| panic!("no bottom border:\n{text}"));
        let inside = &lines[top..bottom];
        for expected in [
            "t     choose a theme",
            "worktree: main, or the name of a linked git worktree.",
        ] {
            assert!(
                inside.iter().any(|l| l.contains(expected)),
                "{schedule:?} missing {expected:?}:\n{text}"
            );
        }
        // The last note is not the box's last row: nothing was cut off.
        let last = inside
            .iter()
            .rposition(|l| l.contains("worktree: main"))
            .unwrap();
        assert!(last + 1 < inside.len(), "{text}");
    }
}

/// Every colour used on screen, foreground and background.
fn colours(buffer: &Buffer) -> Vec<Color> {
    buffer
        .content()
        .iter()
        .flat_map(|cell| [cell.fg, cell.bg])
        .filter(|colour| *colour != Color::Reset)
        .collect()
}

fn themed_app(theme: Theme, no_color: bool) -> App {
    let settings = Settings {
        theme,
        ..Settings::default()
    };
    let mut app = App::new(Schedule::fixed()).with_settings(settings);
    app.no_color = no_color;
    app.apply(demo_update());
    press(&mut app, KeyCode::Char('j'));
    app
}

#[test]
fn the_terminal_theme_uses_only_named_colours() {
    let mut app = themed_app(Theme::Terminal, false);
    for help in [false, true] {
        app.show_help = help;
        let used = colours(&buffer(&mut app, 130, 24));
        assert!(!used.is_empty(), "status colours are used");
        assert!(
            used.iter()
                .all(|c| !matches!(c, Color::Rgb(..) | Color::Indexed(..))),
            "{used:?}"
        );
    }
}

#[test]
fn the_default_theme_shades_its_bars() {
    let mut app = themed_app(Theme::Standard, false);
    let buffer = buffer(&mut app, 130, 24);
    let rgb = colours(&buffer)
        .into_iter()
        .filter(|c| matches!(c, Color::Rgb(..)))
        .count();
    assert!(rgb > 20, "bars, gauge, sparkline and border: {rgb}");
    // A bar's cells change colour along it.
    // Row 1, after `Current usage `.
    let bar: Vec<Color> = (14..21).map(|x| buffer[(x, 1)].fg).collect();
    assert!(bar.windows(2).any(|w| w[0] != w[1]), "{bar:?}");
}

#[test]
fn no_colour_means_no_colour_in_any_theme() {
    for theme in Theme::ALL {
        let mut app = themed_app(theme, true);
        for help in [false, true] {
            app.show_help = help;
            let used = colours(&buffer(&mut app, 130, 24));
            assert!(used.is_empty(), "{theme}: {used:?}");
        }
        // Attributes are still used.
        let buffer = buffer(&mut app, 130, 24);
        assert!(buffer
            .content()
            .iter()
            .any(|cell| !cell.modifier.is_empty()));
    }
}

// ------------------------------------------------------------ everyday keys

fn names(app: &App) -> Vec<String> {
    app.sessions().iter().map(Session::display_name).collect()
}

const DEFAULT_BG: Color = Color::Rgb(0x1a, 0x1a, 0x1a);

#[test]
fn the_default_theme_paints_every_cell() {
    let mut app = demo_app();
    assert_eq!(app.settings.theme, Theme::Standard);
    let buffer = buffer(&mut app, 130, 24);
    let other: Vec<_> = buffer
        .content()
        .iter()
        .filter(|cell| cell.bg != DEFAULT_BG)
        .map(|cell| cell.bg)
        .collect();
    // Only the selected session has another background: the waiting one,
    // on its row and the row under it that says what it waits for.
    assert_eq!(other.len(), 2 * 130, "two full-width rows");
    assert!(other.iter().all(|bg| *bg == Color::Rgb(0x6a, 0x2f, 0x2f)));
}

#[test]
fn every_theme_with_its_own_colours_paints_its_background() {
    for theme in Theme::ALL {
        let mut app = themed_app(theme, false);
        for show_help in [false, true] {
            app.show_help = show_help;
            let buffer = buffer(&mut app, 100, 24);
            let corner = buffer[(99, 23)].bg;
            let middle = buffer[(50, 12)].bg;
            match theme {
                Theme::Terminal => {
                    assert_eq!(corner, Color::Reset, "{theme}")
                }
                _ => {
                    assert!(matches!(corner, Color::Rgb(..)), "{theme}: {corner:?}");
                    // Inside the help box too.
                    assert_eq!(middle, corner, "{theme} help={show_help}");
                }
            }
        }
    }
}

#[test]
fn without_24_bit_colour_no_rgb_is_written() {
    for theme in Theme::ALL {
        let mut app = themed_app(theme, false);
        app.truecolor = false;
        let used = colours(&buffer(&mut app, 130, 24));
        assert!(!used.is_empty(), "{theme}");
        assert!(
            used.iter().all(|c| !matches!(c, Color::Rgb(..))),
            "{theme}: {used:?}"
        );
    }
}

#[test]
fn t_opens_the_picker_and_moving_previews() {
    let mut app = demo_app();
    press(&mut app, KeyCode::Char('t'));
    let picker = app.picker.expect("the picker");
    assert_eq!(Theme::ALL[picker.index], Theme::Standard);
    let lines = screen(&mut app, 80, 24);
    let text = lines.join("\n");
    for name in Theme::NAMES {
        assert!(text.contains(name), "{name}:\n{text}");
    }
    assert!(text.contains("▸ default"), "{text}");
    assert!(text.contains("(now)"), "{text}");
    assert!(text.contains("j/k move · Enter keep · Esc back"), "{text}");

    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.settings.theme, Theme::Dracula, "applied at once");
    let corner = buffer(&mut app, 80, 24)[(79, 23)].bg;
    assert_eq!(
        corner,
        Color::Rgb(0x28, 0x2a, 0x36),
        "dracula behind the box"
    );
    // Other keys do nothing; the ends stop moving.
    for key in [KeyCode::Char('q'), KeyCode::Char('x'), KeyCode::Char('t')] {
        assert_eq!(press(&mut app, key), Action::None);
        assert!(app.picker.is_some());
    }
    for _ in 0..20 {
        press(&mut app, KeyCode::Char('j'));
    }
    assert_eq!(app.settings.theme, Theme::Terminal);
    for _ in 0..20 {
        press(&mut app, KeyCode::Up);
    }
    assert_eq!(app.settings.theme, Theme::Standard);

    // Esc goes back to the theme from before.
    assert_eq!(press(&mut app, KeyCode::Esc), Action::None);
    assert!(app.picker.is_none());
    assert_eq!(app.settings.theme, Theme::Standard);
}

#[test]
fn enter_keeps_the_theme_and_asks_to_save_it() {
    let mut app = demo_app();
    press(&mut app, KeyCode::Char('t'));
    for _ in 0..3 {
        press(&mut app, KeyCode::Char('j'));
    }
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::SaveTheme(Theme::Nord)
    );
    assert!(app.picker.is_none());
    assert_eq!(app.settings.theme, Theme::Nord);

    // The demo keeps it for this run only.
    let mut app = demo_app();
    app.demo = true;
    press(&mut app, KeyCode::Char('t'));
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    assert_eq!(app.settings.theme, Theme::Dracula);
    assert!(bottom(&mut app).starts_with("demo data: theme dracula is used until you quit"));
}

#[test]
fn the_picker_lists_vice_and_choosing_it_applies_it() {
    let mut app = demo_app();
    press(&mut app, KeyCode::Char('t'));
    let text = screen(&mut app, 80, 24).join("\n");
    let nord = text.find("nord").expect("nord");
    let vice = text.find("vice").expect("vice");
    let terminal = text.find("terminal").expect("terminal");
    assert!(nord < vice && vice < terminal, "{text}");
    for _ in 0..4 {
        press(&mut app, KeyCode::Char('j'));
    }
    assert_eq!(app.settings.theme, Theme::Vice, "applied at once");
    assert!(screen(&mut app, 80, 24).join("\n").contains("▸ vice"));
    assert_eq!(
        buffer(&mut app, 80, 24)[(79, 23)].bg,
        Color::Rgb(0x16, 0x0b, 0x1e),
        "vice behind the box"
    );
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::SaveTheme(Theme::Vice)
    );
    assert_eq!(app.settings.theme, Theme::Vice);
}

/// The cells of `word` on row `y`, found by their text.
fn word_cells(buffer: &Buffer, y: u16, word: &str) -> Vec<ratatui::buffer::Cell> {
    let width = buffer.area.width;
    let row: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
    let start = row
        .find(word)
        .unwrap_or_else(|| panic!("{word:?} not in {row:?}"));
    let start = row[..start].chars().count() as u16;
    (start..start + word.chars().count() as u16)
        .map(|x| buffer[(x, y)].clone())
        .collect()
}

#[test]
fn vice_shades_the_program_name_and_heading() {
    let magenta = Color::Rgb(0xc9, 0x34, 0x9b);
    let orange = Color::Rgb(0xff, 0x9b, 0x55);
    let mut app = themed_app(Theme::Vice, false);
    // Wide enough for the heading at the start of the usage line.
    let drawn = buffer(&mut app, 170, 24);
    for (y, word) in [(0, "agentradar"), (1, "Usage limits")] {
        let cells = word_cells(&drawn, y, word);
        let fgs: Vec<Color> = cells.iter().map(|c| c.fg).collect();
        assert_eq!(fgs[0], magenta, "{word}");
        assert_eq!(fgs[fgs.len() - 1], orange, "{word}");
        assert!(fgs.windows(2).all(|w| w[0] != w[1]), "{word}: {fgs:?}");
        assert!(cells.iter().all(|c| c.modifier.contains(Modifier::BOLD)));
    }
    // Another theme keeps one colour for each.
    let mut app = themed_app(Theme::Nord, false);
    // Wide enough for the heading at the start of the usage line.
    let drawn = buffer(&mut app, 170, 24);
    for (y, word) in [(0, "agentradar"), (1, "Usage limits")] {
        let cells = word_cells(&drawn, y, word);
        assert!(
            cells.iter().all(|c| c.fg == Color::Rgb(0x88, 0xc0, 0xd0)),
            "{word}"
        );
    }
    // Without colour, vice keeps the bold but no colour.
    let mut app = themed_app(Theme::Vice, true);
    let drawn = buffer(&mut app, 130, 24);
    let cells = word_cells(&drawn, 0, "agentradar");
    assert!(cells
        .iter()
        .all(|c| c.fg == Color::Reset && c.bg == Color::Reset));
    assert!(cells.iter().all(|c| c.modifier.contains(Modifier::BOLD)));
}

#[test]
fn the_picker_fits_small_screens() {
    let mut app = demo_app();
    press(&mut app, KeyCode::Char('t'));
    for (width, height) in [(80, 24), (40, 12), (12, 5), (1, 1)] {
        let lines = screen(&mut app, width, height);
        assert!(lines
            .iter()
            .all(|l| l.chars().count() <= usize::from(width)));
    }
}

#[test]
fn slash_s_and_i_are_not_keys_and_ctrl_c_still_quits() {
    let mut app = demo_app();
    let status_order = names(&app);
    assert_eq!(
        status_order,
        vec![
            "demo-shop-b2",
            "demo-shop-a1",
            "demo-api-nightly",
            "demo-docs-c3",
            "demo-web-e5",
            "demo-ml-f6",
            "demo-ops-g7",
        ]
    );
    for key in ['/', 's', 'i'] {
        assert_eq!(press(&mut app, KeyCode::Char(key)), Action::None);
        assert_eq!(names(&app), status_order, "{key}");
    }
    // `q` still quits: nothing is taking typed text.
    assert_eq!(press(&mut app, KeyCode::Char('q')), Action::Quit);
    assert_eq!(
        app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Action::Quit
    );
    let lines = screen(&mut app, 130, 24);
    assert!(!table_header(&lines).contains('↓'), "{}", lines.join("\n"));
}

// ------------------------------------------------------------------ actions

use agentradar::actions::Signal;
use agentradar::app::{Request, Target};

fn bottom(app: &mut App) -> String {
    screen(app, 130, 24).pop().unwrap()
}

/// The lines of the stop box, inside its border, on an 80 by 24 screen.
fn dialog(app: &mut App) -> Vec<String> {
    let lines = screen(app, 80, 24);
    let top = lines
        .iter()
        .position(|l| l.contains("┌") && l.contains("top "))
        .unwrap_or_else(|| panic!("no stop box:\n{}", lines.join("\n")));
    let bottom = top + lines[top..].iter().position(|l| l.contains("└")).unwrap();
    lines[top..=bottom]
        .iter()
        .map(|l| l.trim().trim_matches(['│', ' ']).trim().to_string())
        .collect()
}

#[test]
fn x_opens_a_box_that_says_what_the_session_is_doing() {
    let mut app = demo_app_second_row();
    assert_eq!(press(&mut app, KeyCode::Char('x')), Action::None);
    let request = app.prompt.clone().expect("a question");
    assert_eq!(request.signal, Signal::Term);
    assert!(matches!(
        &request.target,
        Target::Session { name, pid: 4101, status: Status::Busy, .. } if name == "demo-shop-a1"
    ));
    let lines = dialog(&mut app);
    let text = lines.join("\n");
    assert!(lines[0].contains("Stop session"), "{text}");
    assert!(has(&lines, "Stop demo-shop-a1?"), "{text}");
    assert!(has(&lines, "status busy · pid 4101"), "{text}");
    assert!(has(&lines, "It gets SIGTERM and exits"), "{text}");
    assert!(has(&lines, "Programs it started keep running."), "{text}");
    assert!(has(&lines, "Enter stop     Esc cancel"), "{text}");

    // The box fits an 80-column screen, and the status word stands out.
    let full = screen(&mut app, 80, 24);
    assert!(full.iter().all(|l| l.chars().count() <= 80));
    let row = full.iter().position(|l| l.contains("status busy")).unwrap();
    let col = full[row].chars().position(|c| c == 'b').unwrap();
    let buffer = buffer(&mut app, 80, 24);
    assert_ne!(
        buffer[(col as u16, row as u16)].fg,
        Color::Reset,
        "busy stands out"
    );
}

#[test]
fn the_screen_behind_an_open_box_fades() {
    use ratatui::style::Modifier;
    let mut app = demo_app_second_row();
    let lines = screen(&mut app, 80, 24);
    let row = lines
        .iter()
        .position(|l| l.contains("demo-shop-a1"))
        .unwrap() as u16;
    let before = buffer(&mut app, 80, 24);
    assert!(!before[(2, row)].modifier.contains(Modifier::DIM));

    for open in [KeyCode::Char('x'), KeyCode::Char('?'), KeyCode::Char('X')] {
        let mut app = demo_app_second_row();
        press(&mut app, open);
        let after = buffer(&mut app, 80, 24);
        // The table row at the left edge, outside any box, is faint.
        let cell = &after[(2, row)];
        assert!(cell.modifier.contains(Modifier::DIM), "{open:?}");
        // In the default theme: its faint text on its own background.
        assert_eq!(cell.fg, Color::Rgb(0x70, 0x70, 0x70), "{open:?}");
        assert_eq!(cell.bg, Color::Rgb(0x1a, 0x1a, 0x1a), "{open:?}");
        assert!(!cell.modifier.contains(Modifier::REVERSED), "{open:?}");
    }

    // Inside the stop box the question is still bold, not faint.
    press(&mut app, KeyCode::Char('x'));
    let lines = screen(&mut app, 80, 24);
    let y = lines
        .iter()
        .position(|l| l.contains("Stop demo-shop-a1?"))
        .unwrap();
    let x = lines[y].chars().position(|c| c == 'S').unwrap();
    let cell = &buffer(&mut app, 80, 24)[(x as u16, y as u16)];
    assert!(cell.modifier.contains(Modifier::BOLD));
    assert!(!cell.modifier.contains(Modifier::DIM));
}

#[test]
fn only_enter_and_esc_answer_the_box() {
    let mut app = demo_app_second_row();
    press(&mut app, KeyCode::Char('x'));
    for key in [
        KeyCode::Char('y'),
        KeyCode::Char('n'),
        KeyCode::Char('q'),
        KeyCode::Char('j'),
    ] {
        assert_eq!(press(&mut app, key), Action::None, "{key:?}");
        assert!(app.prompt.is_some(), "{key:?} left the box open");
    }
    assert_eq!(press(&mut app, KeyCode::Esc), Action::None);
    assert!(app.prompt.is_none());
    assert!(bottom(&mut app).starts_with("cancelled; nothing was stopped"));
    assert!(!screen(&mut app, 80, 24)
        .iter()
        .any(|l| l.contains("Stop session")));
}

#[test]
fn enter_hands_the_stop_to_the_loop() {
    let mut app = demo_app_second_row();
    press(&mut app, KeyCode::Char('x'));
    let action = press(&mut app, KeyCode::Enter);
    let Action::Stop(Request { target, signal }) = action else {
        panic!("expected a stop, got {action:?}");
    };
    assert_eq!(signal, Signal::Term);
    assert!(matches!(target, Target::Session { pid: 4101, .. }));
    assert!(app.prompt.is_none());
}

#[test]
fn a_session_that_did_not_stop_is_offered_a_force_stop() {
    let mut app = demo_app_second_row();
    app.forceable.insert(4101, 1_700_000_000);
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(app.prompt.as_ref().unwrap().signal, Signal::Kill);
    let lines = dialog(&mut app);
    let text = lines.join("\n");
    assert!(lines[0].contains("Force-stop session"), "{text}");
    assert!(has(&lines, "Force-stop demo-shop-a1?"), "{text}");
    assert!(has(&lines, "It gets SIGKILL and stops at once."), "{text}");
    assert!(has(&lines, "Unsaved work is lost."), "{text}");
}

#[test]
fn a_long_name_is_cut_to_fit_the_box() {
    let mut update = demo_update();
    for session in &mut update.snapshot.sessions {
        session.entry.name = Some(format!("demo-{}", "very-long-".repeat(10)));
    }
    let mut app = App::new(Schedule::fixed());
    app.apply(update);
    press(&mut app, KeyCode::Char('x'));
    for (width, height) in [(80, 24), (40, 12), (12, 5), (1, 1)] {
        let lines = screen(&mut app, width, height);
        assert!(lines
            .iter()
            .all(|l| l.chars().count() <= usize::from(width)));
    }
    assert!(has(&dialog(&mut app), "…?"));
}

#[test]
fn the_demo_never_stops_anything_or_jumps() {
    let mut app = demo_app_second_row();
    app.demo = true;
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    assert!(bottom(&mut app).starts_with("demo data: nothing was stopped"));

    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    assert!(bottom(&mut app).starts_with("demo data: there is no tab to go to"));

    press(&mut app, KeyCode::Char('X'));
    press(&mut app, KeyCode::Char('a'));
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    assert!(bottom(&mut app).starts_with("demo data: nothing was stopped"));
}

#[test]
fn enter_jumps_to_the_selected_session() {
    let mut app = demo_app_second_row();
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::Jump {
            pid: 4101,
            name: "demo-shop-a1".to_string()
        }
    );
}

#[test]
fn big_x_lists_orphan_ports_and_stops_one_or_all() {
    let mut app = demo_app();
    press(&mut app, KeyCode::Char('X'));
    assert_eq!(app.orphan_list, Some(0));
    let lines = screen(&mut app, 110, 24);
    let text = lines.join("\n");
    assert!(has(&lines, "orphan ports"), "{text}");
    assert!(
        has(&lines, "8080 python3, left by demo-api-old (ended 4m ago)"),
        "{text}"
    );
    assert!(has(&lines, "Enter stop · a stop all · Esc close"), "{text}");

    // The first Enter picks the port; the box asks; the second stops it.
    assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
    let lines = dialog(&mut app);
    let text = lines.join("\n");
    assert!(lines[0].contains("Stop orphan port"), "{text}");
    assert!(has(&lines, "Stop port 8080?"), "{text}");
    assert!(
        has(&lines, "python3 · pid 4301 · left by demo-api-old"),
        "{text}"
    );
    let Action::Stop(request) = press(&mut app, KeyCode::Enter) else {
        panic!("expected a stop");
    };
    assert!(matches!(request.target, Target::Port(ref o) if o.port == 8080 && o.pid == 4301));

    press(&mut app, KeyCode::Char('a'));
    let lines = dialog(&mut app);
    assert!(
        has(&lines, "Stop the only orphan port?"),
        "{}",
        lines.join("\n")
    );
    assert!(has(&lines, "port 8080"), "{}", lines.join("\n"));
    let Action::Stop(request) = press(&mut app, KeyCode::Enter) else {
        panic!("expected a stop");
    };
    assert!(matches!(request.target, Target::Ports(ref all) if all.len() == 1));

    press(&mut app, KeyCode::Esc);
    assert_eq!(app.orphan_list, None);
    assert_eq!(press(&mut app, KeyCode::Esc), Action::Quit);
}

#[test]
fn big_x_without_orphans_says_so() {
    let mut update = demo_update();
    update.snapshot.orphan_ports.clear();
    let mut app = App::new(Schedule::fixed());
    app.apply(update);
    press(&mut app, KeyCode::Char('X'));
    assert_eq!(app.orphan_list, None);
    assert!(bottom(&mut app).starts_with("no orphan ports"));
}

#[test]
fn the_help_no_longer_lists_j_and_k() {
    let mut app = demo_app();
    press(&mut app, KeyCode::Char('?'));
    let text = screen(&mut app, 80, 24).join("\n");
    assert!(text.contains("┌ help "), "{text}");
    assert!(!text.contains("j k"), "{text}");
    assert!(!text.contains("next / previous row"), "{text}");
}
