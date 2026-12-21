//! Headless UI integration tests: the real `NotekiApp` view in a GPUI test
//! window, on a temporary copy of the demo vault. Time is simulated, so the
//! one-second autosave is checked deterministically.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    px, size, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, Point,
    TestAppContext, Window, WindowBounds, WindowOptions,
};
use noteki::app::{register_keybindings, AppConfig, NotekiApp, AUTOSAVE_DELAY};
use noteki::core::tabs::OpenIn;

// ---- Fixtures ----

struct Fixture {
    dir: PathBuf,
    vault: PathBuf,
    window: AnyWindowHandle,
    app: Entity<NotekiApp>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn temp_dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "noteki-ui-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Canonical, as the app canonicalizes the vault root (/var → /private/var).
    std::fs::canonicalize(dir).unwrap()
}

fn open_app(
    cx: &mut TestAppContext,
    dir: &Path,
    vault: &Path,
) -> (AnyWindowHandle, Entity<NotekiApp>) {
    std::fs::create_dir_all(dir.join("Trash")).unwrap();
    let config = AppConfig {
        settings_path: Some(dir.join("settings.json")),
        vault: Some(vault.to_path_buf()),
        watch: false, // tests deliver file-system changes themselves
        trash_dir: Some(dir.join("Trash")),
        slot: 0,
    };
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    cx.update(|cx| {
        gpui_kit::init(cx);
        register_keybindings(cx);
        let bounds = Bounds {
            origin: Point::default(),
            size: size(px(1280.), px(800.)),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        let task = gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| NotekiApp::new(config, window, cx))
        });
        cx.spawn(async move |_| {
            *out.borrow_mut() = Some(task.await.expect("window"));
        })
        .detach();
    });
    cx.run_until_parked();
    let result = slot.borrow_mut().take().expect("window opened");
    result
}

fn fixture(cx: &mut TestAppContext) -> Fixture {
    let dir = temp_dir();
    let vault = dir.join("vault");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/demo-vault"),
        &vault,
    );
    let (window, app) = open_app(cx, &dir, &vault);
    let f = Fixture {
        dir,
        vault,
        window,
        app,
    };
    frame(cx, &f);
    f
}

fn app<R>(
    cx: &mut TestAppContext,
    f: &Fixture,
    run: impl FnOnce(&mut NotekiApp, &mut Window, &mut Context<NotekiApp>) -> R,
) -> R {
    let app = f.app.clone();
    cx.update_window(f.window, |_, window, cx| {
        app.update(cx, |a, cx| run(a, window, cx))
    })
    .unwrap()
}

fn ui<R>(cx: &mut TestAppContext, f: &Fixture, run: impl FnOnce(&mut Window, &mut App) -> R) -> R {
    cx.update_window(f.window, |_, window, cx| run(window, cx))
        .unwrap()
}

fn frame(cx: &mut TestAppContext, f: &Fixture) {
    cx.run_until_parked();
    ui(cx, f, |window, cx| window.render_frame(cx));
}

fn read(f: &Fixture, rel: &str) -> String {
    std::fs::read_to_string(f.vault.join(rel)).unwrap()
}

fn status(cx: &mut TestAppContext, f: &Fixture) -> String {
    frame(cx, f);
    ui(cx, f, |window, _| {
        window
            .find("status")
            .label()
            .unwrap_or_default()
            .to_string()
    })
}

fn type_in_editor(cx: &mut TestAppContext, f: &Fixture, text: &str) {
    app(cx, f, |a, window, cx| {
        a.editor().clone().update(cx, |ed, cx| ed.focus(window, cx))
    });
    frame(cx, f);
    ui(cx, f, |window, cx| window.input(text, cx));
    cx.run_until_parked();
}

fn wait_autosave(cx: &mut TestAppContext) {
    cx.executor()
        .advance_clock(AUTOSAVE_DELAY + Duration::from_millis(50));
    cx.run_until_parked();
}

fn external_write(cx: &mut TestAppContext, f: &Fixture, rel: &str, text: Option<&str>) {
    let abs = f.vault.join(rel);
    match text {
        Some(t) => std::fs::write(&abs, t).unwrap(),
        None => std::fs::remove_file(&abs).unwrap(),
    }
    app(cx, f, |a, window, cx| {
        a.handle_fs_changes(&[abs], window, cx)
    });
    frame(cx, f);
}

// ---- Opening ----

#[gpui_kit::test]
fn opens_the_welcome_note_in_the_editor(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let (path, text) = app(cx, &f, |a, _, cx| {
        (a.active_path().map(str::to_string), a.editor_text(cx))
    });
    assert_eq!(path.as_deref(), Some("Welcome.md"));
    assert_eq!(text, read(&f, "Welcome.md"));
    assert_eq!(status(cx, &f), "Saved");
    assert_eq!(
        app(cx, &f, |a, _, _| a
            .outline()
            .first()
            .map(|h| h.text.clone())),
        Some("Welcome to Noteki".into())
    );
}

#[gpui_kit::test]
fn clicking_a_folder_expands_it_once(cx: &mut TestAppContext) {
    // Regression: the tree and the row both toggled the folder, so it never opened.
    let f = fixture(cx);
    ui(cx, &f, |window, cx| {
        window.within("file-tree").click(0usize, cx)
    }); // "Daily"
    frame(cx, &f);
    assert!(app(cx, &f, |a, _, _| a
        .expanded_folders()
        .contains("Daily")));
    ui(cx, &f, |window, cx| {
        window.within("file-tree").click(0usize, cx)
    });
    frame(cx, &f);
    assert!(!app(cx, &f, |a, _, _| a
        .expanded_folders()
        .contains("Daily")));
}

#[gpui_kit::test]
fn an_empty_folder_is_a_folder_not_a_note_to_open(cx: &mut TestAppContext) {
    // Regression: the tree took a folder with nothing in it for a file, and a
    // click said "Not found: Excalidraw".
    let dir = temp_dir();
    let vault = dir.join("vault");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/demo-vault"),
        &vault,
    );
    std::fs::create_dir(vault.join("Aaa Excalidraw")).unwrap();
    let (window, app_entity) = open_app(cx, &dir, &vault);
    let f = Fixture {
        dir,
        vault,
        window,
        app: app_entity,
    };
    frame(cx, &f);
    let before = app(cx, &f, |a, _, _| a.active_path().map(str::to_string));
    ui(cx, &f, |window, cx| {
        window.within("file-tree").click(0usize, cx)
    });
    frame(cx, &f);
    assert!(!status(cx, &f).contains("Not found"), "{}", status(cx, &f));
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)),
        before
    );
}

#[gpui_kit::test]
fn one_button_opens_every_folder_of_files_and_closes_them_again(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let expanded = |cx: &mut TestAppContext| app(cx, &f, |a, _, _| a.expanded_folders().len());
    assert_eq!(expanded(cx), 0);
    ui(cx, &f, |w, cx| w.click("files-expand-all", cx));
    frame(cx, &f);
    let all = expanded(cx);
    assert!(all >= 5, "every folder, nested ones too: {all}");
    assert!(app(cx, &f, |a, _, _| a
        .expanded_folders()
        .contains("Projects")));
    ui(cx, &f, |w, cx| w.click("files-collapse-all", cx));
    frame(cx, &f);
    assert_eq!(expanded(cx), 0);
    // The same row makes a Note.
    ui(cx, &f, |w, cx| w.click("files-new-note", cx));
    frame(cx, &f);
    ui(cx, &f, |window, cx| window.input("Dal bottone", cx));
    press(cx, &f, "enter");
    frame(cx, &f);
    assert!(f.vault.join("Dal bottone.md").exists());
}

#[gpui_kit::test]
fn clicking_a_note_in_the_tree_opens_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    // Folders first (Daily, Media, Meetings, Physics, Projects), then Ideas.md.
    ui(cx, &f, |window, cx| {
        window.within("file-tree").click(5usize, cx)
    });
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)).as_deref(),
        Some("Ideas.md")
    );
}

#[gpui_kit::test]
fn cmd_backspace_trashes_the_note_selected_in_files_only(cx: &mut TestAppContext) {
    let f = fixture(cx);
    // In the editor it deletes to the start of the line, as before.
    editor_with(cx, &f, "uno due", 7);
    press(cx, &f, "cmd-backspace");
    assert_eq!(editor_state(cx, &f).0, "");
    assert!(f.vault.join("Ideas.md").exists());
    ui(cx, &f, |window, cx| {
        window.within("file-tree").click(5usize, cx)
    }); // Ideas.md
    frame(cx, &f);
    // In Files: ⌘⌫ as in the Finder, Delete on Linux.
    let trash = if cfg!(target_os = "macos") {
        "cmd-backspace"
    } else {
        "delete"
    };
    ui(cx, &f, |window, cx| window.press(trash, cx));
    cx.run_until_parked();
    assert!(!f.vault.join("Ideas.md").exists());
    assert!(f.dir.join("Trash/Ideas.md").is_file());
}

#[gpui_kit::test]
fn a_middle_click_on_a_note_opens_it_in_a_new_tab(cx: &mut TestAppContext) {
    use gpui_kit::test::ClickOptions;
    let f = fixture(cx);
    let tabs = app(cx, &f, |a, _, _| a.tabs().len());
    let middle = ClickOptions::new().with_button(gpui_kit::MouseButton::Middle);
    ui(cx, &f, |window, cx| {
        window
            .within("file-tree")
            .click_with_options(5usize, middle, cx)
    }); // Ideas.md
    frame(cx, &f);
    assert_eq!(app(cx, &f, |a, _, _| a.tabs().len()), tabs + 1);
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)).as_deref(),
        Some("Ideas.md")
    );
}

#[gpui_kit::test]
fn files_from_the_finder_go_to_a_tab_files_or_a_window_of_their_own(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let tabs = app(cx, &f, |a, _, _| a.tabs().len());
    let ideas = f.vault.join("Ideas.md");
    app(cx, &f, |a, w, cx| a.open_external(&ideas, w, cx));
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, _| (
            a.active_path().map(str::to_string),
            a.tabs().len()
        )),
        (Some("Ideas.md".into()), tabs + 1),
        "a new Tab, the others kept"
    );

    let daily = f.vault.join("Daily");
    app(cx, &f, |a, w, cx| a.open_external(&daily, w, cx));
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, cx| a.selected_in_files(cx)).as_deref(),
        Some("Daily")
    );

    // A Markdown file outside the Vault: a Loose file, saved where it is.
    let loose = f.dir.join("Fuori.md");
    std::fs::write(&loose, "fuori").unwrap();
    let before = cx.update(|cx| cx.windows().len());
    app(cx, &f, |a, w, cx| a.open_external(&loose, w, cx));
    cx.run_until_parked();
    let windows = cx.update(|cx| cx.windows());
    assert_eq!(windows.len(), before + 1, "a window of its own");
    let window = *windows.iter().find(|w| **w != f.window).unwrap();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.update_window(window, |_, window, cx| window.input("Ecco ", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&loose).unwrap(),
        "fuori",
        "saved too early"
    );
    wait_autosave(cx);
    assert_eq!(std::fs::read_to_string(&loose).unwrap(), "Ecco fuori");
    assert_eq!(
        app(cx, &f, |a, _, _| a.tabs().len()),
        tabs + 1,
        "nothing added to the Vault's window"
    );
}

// ---- Settings ----

#[gpui_kit::test]
fn the_text_column_stays_in_the_middle_of_the_pane(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "testo", 0);
    // (text size, characters): narrower than the 770px pane, then wider.
    for (size, chars, narrower) in [(15., 60, true), (10., 120, true), (15., 200, false)] {
        app(cx, &f, |a, w, cx| {
            a.update_settings(
                |s| {
                    s.font_size = size;
                    s.line_length = chars;
                },
                w,
                cx,
            )
        });
        let p = pane(cx, &f);
        let left = point_at(cx, &f, 0).0 - 1. - f32::from(p.origin.x);
        let column = size * chars as f32 * 0.5;
        if narrower {
            let right = f32::from(p.size.width) - left - column;
            assert!(
                (left - right).abs() < 1.,
                "{size} pt, {chars}: {left} | {right}"
            );
        } else {
            // As wide as the pane: its margin on each side.
            assert_eq!(left, 24., "{size} pt, {chars}");
        }
    }
}

#[gpui_kit::test]
fn a_shorter_line_length_rewraps_and_is_saved(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let long = "parola ".repeat(60);
    std::fs::write(f.vault.join("Lunga.md"), &long).unwrap();
    let abs = f.vault.join("Lunga.md");
    app(cx, &f, |a, w, cx| {
        a.handle_fs_changes(&[abs], w, cx);
        a.open_path("Lunga.md", OpenIn::CurrentTab, w, cx)
    });
    frame(cx, &f);
    let bottom = |cx: &mut TestAppContext| {
        frame(cx, &f);
        app(cx, &f, |a, _, cx| {
            f32::from(
                a.editor()
                    .read(cx)
                    .caret_bounds(long.len())
                    .unwrap()
                    .origin
                    .y,
            )
        })
    };
    let wide = bottom(cx);
    app(cx, &f, |a, w, cx| {
        a.update_settings(|s| s.line_length = 40, w, cx)
    });
    let narrow = bottom(cx);
    assert!(
        narrow > wide,
        "more rows at 40 characters: {wide} → {narrow}"
    );
    app(cx, &f, |a, w, cx| {
        a.update_settings(|s| s.limit_line_length = false, w, cx)
    });
    assert!(bottom(cx) <= wide, "no limit: as wide as the window");
    let saved = std::fs::read_to_string(f.dir.join("settings.json")).unwrap();
    assert!(saved.contains("\"line_length\": 40"), "{saved}");
}

#[gpui_kit::test]
fn an_excluded_folder_leaves_the_vault_and_closes_its_tabs(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Daily/2026-11-12.md", OpenIn::NewTab, w, cx)
    });
    frame(cx, &f);
    assert!(app(cx, &f, |a, _, _| a
        .tabs()
        .contains("Daily/2026-11-12.md")));
    let root = app(cx, &f, |a, _, _| a.vault().unwrap().root.clone());
    let key = root.to_string_lossy().to_string();
    app(cx, &f, |a, w, cx| {
        a.update_settings(
            |s| {
                s.excluded_folders.insert(key, vec!["daily".into()]);
            },
            w,
            cx,
        )
    });
    frame(cx, &f);
    let (in_vault, tab) = app(cx, &f, |a, _, _| {
        (
            a.vault().unwrap().contains("Daily/2026-11-12.md"),
            a.tabs().contains("Daily/2026-11-12.md"),
        )
    });
    assert!(
        !in_vault && !tab,
        "left out, in any letter case, and its Tab closed"
    );
}

#[gpui_kit::test]
fn the_settings_window_opens_once(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let before = cx.update(|cx| cx.windows().len());
    ui(cx, &f, |w, cx| w.click("settings", cx));
    app(cx, &f, |a, w, cx| a.open_settings(w, cx));
    cx.run_until_parked();
    let windows = cx.update(|cx| cx.windows());
    assert_eq!(windows.len(), before + 1);
    let settings = *windows.iter().find(|w| **w != f.window).unwrap();
    // Choosing a theme there applies it to the Vault's window and saves it.
    let click_label = |cx: &mut TestAppContext, label: &str| {
        use gpui_kit::test::TestQueryExt as _;
        use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
        cx.update_window(settings, |_, window, cx| {
            window.render_frame(cx);
            let at = window.find_by_label(label).bounds().center();
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
    };
    click_label(cx, "Theme: Ayu");
    click_label(cx, "Everforest");
    assert_eq!(
        app(cx, &f, |a, _, _| a.theme_name()),
        noteki::theme::NotekiThemeName::Everforest
    );
    let saved = std::fs::read_to_string(f.dir.join("settings.json")).unwrap();
    assert!(saved.to_lowercase().contains("everforest"), "{saved}");
    // One page: Light or dark and the text's Restore Defaults are on it too.
    click_label(cx, "Dark");
    assert_eq!(
        app(cx, &f, |a, _, _| a.settings().appearance),
        noteki::theme::AppearanceMode::Dark
    );
    app(cx, &f, |a, w, cx| {
        a.update_settings(|s| s.font_size = 20., w, cx)
    });
    click_label(cx, "Restore Defaults");
    assert_eq!(app(cx, &f, |a, _, _| a.settings().font_size), 15.);
    // ⌘W closes it, as any Mac window.
    let key = os_key("cmd-w").unwrap();
    cx.update_window(settings, |_, window, cx| window.press(&key, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.windows().len()), before);
}

// ---- Export ----

#[gpui_kit::test]
fn export_as_html_writes_one_page_with_the_image_inside(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Welcome.md", OpenIn::CurrentTab, w, cx)
    });
    app(cx, &f, |a, _, cx| a.export_html(cx));
    let target = f.dir.join("Welcome.html");
    let chosen = target.clone();
    cx.simulate_new_path_selection(move |_| Some(chosen));
    cx.run_until_parked();
    let html = std::fs::read_to_string(&target).unwrap();
    assert!(
        html.contains("<h1>Welcome to Noteki</h1>"),
        "{}",
        &html[..html.len().min(400)]
    );
    assert!(
        html.contains("src=\"data:image/png;base64,"),
        "the Vault's image put in"
    );
    assert!(!html.contains("noteki-link:") && !html.contains("noteki-embed:"));
}

// ---- Windows ----

/// The Noteki view of every window open but `except`.
fn other_apps(
    cx: &mut TestAppContext,
    except: &[AnyWindowHandle],
) -> Vec<(AnyWindowHandle, Entity<NotekiApp>)> {
    let windows = cx.update(|cx| cx.windows());
    windows
        .into_iter()
        .filter(|w| !except.contains(w))
        .filter_map(|w| {
            cx.update_window(w, |root, _, cx| {
                root.downcast::<gpui_kit::base::Root>()
                    .ok()
                    .and_then(|r| r.read(cx).view().clone().downcast::<NotekiApp>().ok())
            })
            .ok()
            .flatten()
            .map(|a| (w, a))
        })
        .collect()
}

fn tab_paths(cx: &mut TestAppContext, app: &Entity<NotekiApp>) -> Vec<String> {
    cx.update(|cx| app.read(cx).tabs().iter().map(|t| t.path.clone()).collect())
}

#[gpui_kit::test]
fn a_second_window_has_its_own_tabs_and_follows_the_file(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    app(cx, &f, |a, _, cx| a.open_another_window(cx));
    cx.run_until_parked();
    let others = other_apps(cx, &[f.window]);
    assert_eq!(others.len(), 1, "⇧⌘N opens one window");
    let (w2, b) = others[0].clone();
    let in_b = |cx: &mut TestAppContext,
                run: &dyn Fn(&mut NotekiApp, &mut Window, &mut Context<NotekiApp>)| {
        cx.update_window(w2, |_, window, cx| b.update(cx, |b, cx| run(b, window, cx)))
            .unwrap();
        cx.run_until_parked();
    };
    in_b(cx, &|b, w, cx| {
        b.open_path("Projects/Launch plan.md", OpenIn::CurrentTab, w, cx);
        b.open_path("Ideas.md", OpenIn::NewTab, w, cx);
    });
    assert!(tab_paths(cx, &b).contains(&"Projects/Launch plan.md".to_string()));
    assert!(
        !app(cx, &f, |a, _, _| a
            .tabs()
            .contains("Projects/Launch plan.md")),
        "its own Tabs"
    );

    // Typed in the first window, saved, and seen by the second through the file.
    type_in_editor(cx, &f, "Insieme ");
    wait_autosave(cx);
    let abs = f.vault.join("Ideas.md");
    in_b(cx, &|b, w, cx| b.handle_fs_changes(&[abs.clone()], w, cx));
    let text_b = cx.update(|cx| b.read(cx).editor_text(cx));
    assert!(text_b.starts_with("Insieme "), "{text_b}");

    // A setting changed in one window reaches the other.
    app(cx, &f, |a, w, cx| {
        a.update_settings(|s| s.font_size = 21., w, cx)
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| b.read(cx).settings().font_size), 21.);

    // Its Tabs come back at the next launch; the first window's stay its own.
    let saved = noteki::app::settings::load(Some(&f.dir.join("settings.json")));
    let root = app(cx, &f, |a, _, _| {
        a.vault().unwrap().root.to_string_lossy().to_string()
    });
    let b_tabs = &saved.sessions[&format!("{root}#1")].open_tabs;
    assert!(
        b_tabs.contains(&"Projects/Launch plan.md".to_string()),
        "{b_tabs:?}"
    );
    assert!(!saved.sessions[&root]
        .open_tabs
        .contains(&"Projects/Launch plan.md".to_string()));
    cx.update_window(w2, |_, window, _| window.remove_window())
        .unwrap(); // as at quit
    cx.run_until_parked();
    let (relaunched, _) = open_app(cx, &f.dir, &f.vault);
    cx.run_until_parked();
    let restored = other_apps(cx, &[f.window, relaunched]);
    assert_eq!(restored.len(), 1, "the second window reopened");
    let tabs = tab_paths(cx, &restored[0].1);
    assert!(
        tabs.contains(&"Projects/Launch plan.md".to_string()),
        "{tabs:?}"
    );
}

/// ADR 0010: a rename or a move to the Trash made in one window reaches the
/// others at once. A folder's move reaches the watcher as the folder alone.
#[gpui_kit::test]
fn a_rename_or_the_trash_in_one_window_reaches_the_others(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, _, cx| a.open_another_window(cx));
    cx.run_until_parked();
    let (w2, b) = other_apps(cx, &[f.window])[0].clone();
    let in_b = |cx: &mut TestAppContext,
                run: &dyn Fn(&mut NotekiApp, &mut Window, &mut Context<NotekiApp>)| {
        cx.update_window(w2, |_, window, cx| b.update(cx, |b, cx| run(b, window, cx)))
            .unwrap();
        cx.run_until_parked();
    };
    in_b(cx, &|b, w, cx| {
        b.open_path("Physics/Euler's identity.md", OpenIn::CurrentTab, w, cx);
        b.open_path("Ideas.md", OpenIn::NewTab, w, cx);
    });
    // Typed in the second window, not saved yet.
    in_b(cx, &|b, w, cx| {
        b.editor().clone().update(cx, |ed, cx| ed.focus(w, cx))
    });
    cx.update_window(w2, |_, window, cx| {
        window.render_frame(cx);
        window.input("Da B ", cx);
    })
    .unwrap();
    cx.run_until_parked();

    app(cx, &f, |a, w, cx| a.rename("Physics", "Science", w, cx)).unwrap();
    cx.run_until_parked();
    let tabs = tab_paths(cx, &b);
    assert!(
        tabs.contains(&"Science/Euler's identity.md".to_string()),
        "the second window's Tab follows the folder: {tabs:?}"
    );

    app(cx, &f, |a, w, cx| a.trash("Ideas.md", w, cx)).unwrap();
    cx.run_until_parked();
    let trashed = std::fs::read_to_string(f.dir.join("Trash/Ideas.md")).unwrap();
    assert!(
        trashed.starts_with("Da B "),
        "the second window's text saved before the move: {trashed}"
    );
    assert!(!tab_paths(cx, &b).contains(&"Ideas.md".to_string()));
    let b_status = cx
        .update_window(w2, |_, window, cx| {
            window.render_frame(cx);
            window
                .find("status")
                .label()
                .unwrap_or_default()
                .to_string()
        })
        .unwrap();
    assert!(!b_status.contains("Deleted by another app"), "{b_status}");
}

#[gpui_kit::test]
fn choosing_another_vault_closes_the_other_windows(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, _, cx| a.open_another_window(cx));
    cx.run_until_parked();
    assert_eq!(other_apps(cx, &[f.window]).len(), 1);
    let other = f.dir.join("Altro");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("Nota.md"), "x").unwrap();
    app(cx, &f, |a, w, cx| a.open_vault(&other, w, cx)).unwrap();
    cx.run_until_parked();
    assert!(other_apps(cx, &[f.window]).is_empty());
    let saved = noteki::app::settings::load(Some(&f.dir.join("settings.json")));
    assert!(
        !saved.sessions.keys().any(|k| k.ends_with("#1")),
        "{:?}",
        saved.sessions.keys()
    );
}

// ---- Saving ----

#[gpui_kit::test]
fn typing_saves_about_a_second_later(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let before = read(&f, "Ideas.md");
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    type_in_editor(cx, &f, "Typed ");
    assert_eq!(read(&f, "Ideas.md"), before, "saved too early");
    assert_eq!(status(cx, &f), "Edited");

    cx.executor().advance_clock(AUTOSAVE_DELAY / 2);
    type_in_editor(cx, &f, "more ");
    cx.executor()
        .advance_clock(AUTOSAVE_DELAY / 2 + Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(
        read(&f, "Ideas.md"),
        before,
        "the delay restarts at each change"
    );

    wait_autosave(cx);
    assert_eq!(read(&f, "Ideas.md"), format!("Typed more {before}"));
    assert_eq!(status(cx, &f), "Saved");
}

#[gpui_kit::test]
fn switching_notes_saves_the_one_left(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    type_in_editor(cx, &f, "X");
    app(cx, &f, |a, w, cx| {
        a.open_path("Reading list.md", OpenIn::CurrentTab, w, cx)
    });
    assert!(read(&f, "Ideas.md").starts_with("X# Ideas"));
}

// ---- External changes ----

#[gpui_kit::test]
fn external_change_reloads_a_clean_note_keeping_the_cursor(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(3..3, cx))
    });
    let new = format!("{}- Added by another app\n", read(&f, "Ideas.md"));
    external_write(cx, &f, "Ideas.md", Some(&new));
    let (text, cursor) = app(cx, &f, |a, _, cx| {
        (a.editor_text(cx), a.editor().read(cx).cursor())
    });
    assert_eq!(text, new);
    assert_eq!(cursor, 3);
}

#[gpui_kit::test]
fn external_change_merges_with_unsaved_edits_and_saves(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    type_in_editor(cx, &f, "Mine ");
    let theirs = read(&f, "Ideas.md").replace("Graph view?", "Graph view (theirs)?");
    external_write(cx, &f, "Ideas.md", Some(&theirs));
    let merged = format!("Mine {theirs}");
    assert_eq!(app(cx, &f, |a, _, cx| a.editor_text(cx)), merged);
    assert_eq!(read(&f, "Ideas.md"), merged, "a merge is saved at once");
}

#[gpui_kit::test]
fn conflict_shows_a_banner_and_keep_mine_wins(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    type_in_editor(cx, &f, "Mine ");
    external_write(cx, &f, "Ideas.md", Some("Theirs # Ideas\n"));
    assert!(ui(cx, &f, |w, _| w.find("conflict-banner").visible()));
    wait_autosave(cx);
    assert_eq!(
        read(&f, "Ideas.md"),
        "Theirs # Ideas\n",
        "no save during a conflict"
    );

    ui(cx, &f, |w, cx| w.click("keep-mine", cx));
    frame(cx, &f);
    assert!(read(&f, "Ideas.md").starts_with("Mine # Ideas"));
    assert!(ui(cx, &f, |w, _| w.try_find("conflict-banner").is_none()));
}

#[gpui_kit::test]
fn conflict_take_theirs_replaces_the_editor_text(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    type_in_editor(cx, &f, "Mine ");
    external_write(cx, &f, "Ideas.md", Some("Theirs # Ideas\n"));
    ui(cx, &f, |w, cx| w.click("take-theirs", cx));
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, cx| a.editor_text(cx)),
        "Theirs # Ideas\n"
    );
    wait_autosave(cx);
    assert_eq!(read(&f, "Ideas.md"), "Theirs # Ideas\n");
}

#[gpui_kit::test]
fn deleted_note_is_kept_on_screen_until_saved_again(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    type_in_editor(cx, &f, "Keep ");
    external_write(cx, &f, "Ideas.md", None);
    assert!(ui(cx, &f, |w, _| w.find("deleted-banner").visible()));
    wait_autosave(cx);
    assert!(
        !f.vault.join("Ideas.md").exists(),
        "autosave must not recreate a deleted note"
    );

    ui(cx, &f, |w, cx| w.click("save-again", cx));
    frame(cx, &f);
    assert!(read(&f, "Ideas.md").starts_with("Keep # Ideas"));
}

#[gpui_kit::test]
fn a_rename_by_another_app_is_followed(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    let (old, new) = (
        f.vault.join("Ideas.md"),
        f.vault.join("Projects/Ideas moved.md"),
    );
    std::fs::rename(&old, &new).unwrap();
    app(cx, &f, |a, w, cx| a.handle_fs_changes(&[old, new], w, cx));
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)).as_deref(),
        Some("Projects/Ideas moved.md")
    );
    assert!(ui(cx, &f, |w, _| w.try_find("deleted-banner").is_none()));
}

// ---- Links ----

#[gpui_kit::test]
fn links_open_notes_and_back_returns(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.follow_link("Launch plan", None, false, w, cx)
    });
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)).as_deref(),
        Some("Projects/Launch plan.md")
    );
    ui(cx, &f, |w, cx| w.click("nav-back", cx));
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)).as_deref(),
        Some("Welcome.md")
    );
}

#[gpui_kit::test]
fn following_an_unresolved_link_creates_an_empty_note_next_to_the_source(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Physics/Euler's identity.md", OpenIn::CurrentTab, w, cx)
    });
    app(cx, &f, |a, w, cx| {
        a.follow_link("Brand new", None, false, w, cx)
    });
    assert_eq!(read(&f, "Physics/Brand new.md"), "");
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)).as_deref(),
        Some("Physics/Brand new.md")
    );
    // Never over an existing file, nor with a refused character.
    app(cx, &f, |a, w, cx| {
        a.follow_link("bad:name", None, false, w, cx)
    });
    assert!(status(cx, &f).contains("Cannot create"));
}

#[gpui_kit::test]
fn rename_and_trash_follow_open_tabs(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::NewTab, w, cx)
    });
    type_in_editor(cx, &f, "Edit ");
    let new = app(cx, &f, |a, w, cx| a.rename("Ideas.md", "Thoughts", w, cx)).unwrap();
    assert_eq!(new, "Thoughts.md");
    assert!(
        read(&f, "Thoughts.md").starts_with("Edit # Ideas"),
        "unsaved text saved before the rename"
    );
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)).as_deref(),
        Some("Thoughts.md")
    );

    type_in_editor(cx, &f, "Last ");
    app(cx, &f, |a, w, cx| a.trash("Thoughts.md", w, cx)).unwrap();
    assert!(!f.vault.join("Thoughts.md").exists());
    let trashed = std::fs::read_to_string(f.dir.join("Trash/Thoughts.md")).unwrap();
    assert!(
        trashed.starts_with("Edit Last # Ideas"),
        "saved before the move, keeping the cursor after the rename: {trashed}"
    );
    assert!(app(cx, &f, |a, _, _| !a.tabs().contains("Thoughts.md")));
}

#[gpui_kit::test]
fn renaming_a_folder_moves_its_tabs(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Physics/Euler's identity.md", OpenIn::NewTab, w, cx)
    });
    app(cx, &f, |a, w, cx| a.rename("Physics", "Science", w, cx)).unwrap();
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)).as_deref(),
        Some("Science/Euler's identity.md")
    );
}

#[gpui_kit::test]
fn create_note_and_invalid_names(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let p = app(cx, &f, |a, w, cx| {
        a.create_note("Projects", "Roadmap", w, cx)
    })
    .unwrap();
    assert_eq!(p, "Projects/Roadmap.md");
    assert!(f.vault.join(&p).is_file());
    assert!(app(cx, &f, |a, w, cx| a.create_note("", "a/b", w, cx)).is_err());
    assert!(
        app(cx, &f, |a, w, cx| a
            .create_note("Projects", "Roadmap", w, cx))
        .is_err(),
        "never over an existing file"
    );
}

// ---- Session ----

#[gpui_kit::test]
fn tabs_are_restored_when_the_vault_reopens(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Projects/Launch plan.md", OpenIn::NewTab, w, cx)
    });

    let (window, app2) = open_app(cx, &f.dir, &f.vault);
    cx.run_until_parked();
    let (tabs, active) = cx
        .update_window(window, |_, _, cx| {
            let a = app2.read(cx);
            (
                a.tabs().iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
                a.active_path().map(str::to_string),
            )
        })
        .unwrap();
    assert_eq!(tabs, vec!["Welcome.md", "Projects/Launch plan.md"]);
    assert_eq!(active.as_deref(), Some("Projects/Launch plan.md"));
}

#[gpui_kit::test]
fn crlf_line_endings_and_final_newline_are_kept(cx: &mut TestAppContext) {
    // SPEC › Saving: keeps line endings and the final newline as they were.
    let f = fixture(cx);
    std::fs::write(f.vault.join("Windows.md"), "# Title\r\n\r\nBody\r\n").unwrap();
    app(cx, &f, |a, w, cx| {
        a.handle_fs_changes(&[f.vault.join("Windows.md")], w, cx)
    });
    app(cx, &f, |a, w, cx| {
        a.open_path("Windows.md", OpenIn::CurrentTab, w, cx)
    });
    type_in_editor(cx, &f, "X");
    wait_autosave(cx);
    assert_eq!(read(&f, "Windows.md"), "X# Title\r\n\r\nBody\r\n");
}

// ---- The editor element ----

/// Opens a Note, puts `text` in the editor with the cursor at `cursor`, and focuses it.
fn editor_with(cx: &mut TestAppContext, f: &Fixture, text: &str, cursor: usize) {
    app(cx, f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    let text = text.to_string();
    app(cx, f, |a, window, cx| {
        a.editor().clone().update(cx, |ed, cx| {
            ed.set_text(&text, cursor, cx);
            ed.focus(window, cx);
        })
    });
    frame(cx, f);
}

/// Presses `keys`, written as on the Mac, as this system's keyboard gives them.
fn press(cx: &mut TestAppContext, f: &Fixture, keys: &str) {
    for key in keys.split_whitespace() {
        let key = os_key(key).unwrap_or_else(|| panic!("{key} is the Mac's only"));
        ui(cx, f, |window, cx| window.press(&key, cx));
    }
    cx.run_until_parked();
}

/// A key written as on the Mac, on this system: a line's ends are Home and End
/// on Linux, the rest as `keys::linux` gives it.
fn os_key(key: &str) -> Option<String> {
    if cfg!(target_os = "macos") {
        return Some(key.to_string());
    }
    match key {
        "cmd-left" => Some("home".into()),
        "cmd-right" => Some("end".into()),
        "cmd-shift-left" => Some("shift-home".into()),
        "cmd-shift-right" => Some("shift-end".into()),
        _ => noteki::keys::linux(key),
    }
}

fn editor_state(cx: &mut TestAppContext, f: &Fixture) -> (String, usize) {
    app(cx, f, |a, _, cx| {
        let ed = a.editor().read(cx);
        (ed.text().to_string(), ed.cursor())
    })
}

#[gpui_kit::test]
fn return_in_a_numbered_list_writes_the_next_number(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "", 0);
    type_in_editor(cx, &f, "1. elemento uno");
    press(cx, &f, "enter");
    type_in_editor(cx, &f, "creato quando vado a capo");
    press(cx, &f, "enter enter");
    assert_eq!(
        editor_state(cx, &f).0,
        "1. elemento uno\n2. creato quando vado a capo\n",
        "Return on the empty item ends the list"
    );
    press(cx, &f, "shift-enter");
    type_in_editor(cx, &f, "- a");
    press(cx, &f, "shift-enter");
    assert_eq!(
        editor_state(cx, &f).0.lines().last(),
        Some("- a"),
        "⇧↩ is a newline alone"
    );
}

#[gpui_kit::test]
fn keys_move_by_character_word_and_line_and_delete(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "Ciao, mondo bello\nseconda riga", 0);
    press(cx, &f, "alt-right alt-right");
    assert_eq!(editor_state(cx, &f).1, "Ciao, mondo".len());
    press(cx, &f, "cmd-right");
    assert_eq!(editor_state(cx, &f).1, "Ciao, mondo bello".len());
    press(cx, &f, "alt-backspace");
    assert_eq!(editor_state(cx, &f).0, "Ciao, mondo \nseconda riga");
    press(cx, &f, "backspace enter");
    assert_eq!(editor_state(cx, &f).0, "Ciao, mondo\n\nseconda riga");
    press(cx, &f, "cmd-down left left shift-alt-left");
    let sel = app(cx, &f, |a, _, cx| {
        a.editor().read(cx).selected_text().to_string()
    });
    assert_eq!(sel, "ri");
    type_in_editor(cx, &f, "R");
    assert_eq!(editor_state(cx, &f).0, "Ciao, mondo\n\nseconda Rga");
}

#[gpui_kit::test]
fn typing_marks_the_note_edited_but_set_text_does_not(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "uno", 3);
    assert_ne!(status(cx, &f), "Edited");
    press(cx, &f, "backspace");
    assert_eq!(status(cx, &f), "Edited");
}

#[gpui_kit::test]
fn up_and_down_keep_the_x_across_a_shorter_line(cx: &mut TestAppContext) {
    let f = fixture(cx);
    // Monospace or not, "abcdefgh" is wider than "ab": down from after "abcde"
    // lands at the end of "ab", then back under the "e" on the third line.
    editor_with(cx, &f, "abcdefgh\nab\nabcdefgh", 5);
    press(cx, &f, "down");
    assert_eq!(editor_state(cx, &f).1, 9 + 2);
    press(cx, &f, "down");
    assert_eq!(editor_state(cx, &f).1, 12 + 5);
    press(cx, &f, "up up");
    assert_eq!(editor_state(cx, &f).1, 5);
    press(cx, &f, "up");
    assert_eq!(
        editor_state(cx, &f).1,
        0,
        "up on the first row goes to the start"
    );
    press(cx, &f, "shift-down shift-down shift-down shift-down");
    let (text, cursor) = editor_state(cx, &f);
    assert_eq!(cursor, text.len(), "down on the last row goes to the end");
}

#[gpui_kit::test]
fn a_dead_key_composes_an_accent_through_the_input_handler(cx: &mut TestAppContext) {
    use gpui_kit::test::TestInput;
    use gpui_kit::ElementInputHandler;
    let f = fixture(cx);
    editor_with(cx, &f, "caff", 4);
    let editor = app(cx, &f, |a, _, _| a.editor().clone());
    ui(cx, &f, |window, cx| {
        let bounds = window.find("editor-pane").bounds();
        let mut input = TestInput::new(ElementInputHandler::new(bounds, editor), window);
        input.compose_text(None, "´", Some(1..1), cx);
        assert_eq!(input.marked_text_range(cx), Some(4..5));
        input.commit_text("é", cx);
        assert_eq!(input.marked_text_range(cx), None);
    });
    assert_eq!(editor_state(cx, &f), ("caffé".to_string(), "caffé".len()));
    assert_eq!(status(cx, &f), "Edited");
}

#[gpui_kit::test]
fn the_view_follows_the_cursor_moved_by_keys(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text: String = (0..300).map(|i| format!("Riga {i}\n")).collect();
    editor_with(cx, &f, &text, 0);
    let scrolled = |cx: &mut TestAppContext| {
        app(cx, &f, |a, _, cx| {
            f32::from(-a.editor().read(cx).scroll_offset().y)
        })
    };
    assert_eq!(scrolled(cx), 0.);
    press(cx, &f, "cmd-down");
    frame(cx, &f);
    let at_end = scrolled(cx);
    assert!(at_end > 1000., "scrolled to the end: {at_end}");
    // Typing at the end keeps it in view; moving up a few lines does not scroll.
    press(cx, &f, "up up");
    frame(cx, &f);
    assert_eq!(scrolled(cx), at_end);
    press(cx, &f, "cmd-up");
    frame(cx, &f);
    assert_eq!(scrolled(cx), 0.);
}

#[gpui_kit::test]
fn command_arrows_go_to_the_ends_of_the_wrapped_row(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let long = "parola ".repeat(200);
    let text = format!("{long}\nfine");
    editor_with(cx, &f, &text, 0);
    press(cx, &f, "cmd-right");
    let row_end = editor_state(cx, &f).1;
    assert!(
        row_end > 0 && row_end < long.len(),
        "end of the first row: {row_end}"
    );
    assert!(
        long[..row_end].ends_with("parola"),
        "before the space it wraps at"
    );
    press(cx, &f, "down cmd-left");
    let next_row = editor_state(cx, &f).1;
    assert!(
        next_row > row_end && next_row < long.len(),
        "start of the second row: {next_row}"
    );
    // macOS's Emacs keys; Ctrl is the command key on Linux.
    if cfg!(target_os = "macos") {
        press(cx, &f, "ctrl-e");
        assert_eq!(
            editor_state(cx, &f).1,
            long.len(),
            "⌃E goes to the end of the paragraph"
        );
        press(cx, &f, "ctrl-a");
        assert_eq!(editor_state(cx, &f).1, 0);
    }
}

fn heights(cx: &mut TestAppContext, f: &Fixture) -> Vec<f32> {
    frame(cx, f);
    app(cx, f, |a, _, cx| a.editor().read(cx).line_heights())
}

// ---- Formulas and diagrams ----

#[gpui_kit::test]
fn a_math_block_is_its_formula_until_the_cursor_comes_in(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "testo\n$$\n\\frac{a}{b}\n$$\nfine";
    editor_with(cx, &f, text, 0);
    let h = heights(cx, &f);
    assert!(h[1] > h[0], "the formula on the first line: {h:?}");
    assert_eq!(
        (h[2], h[3]),
        (0., 0.),
        "the block's other lines folded: {h:?}"
    );
    let top = point_at(cx, &f, 0).1;
    let inside = text.find("\\frac").unwrap();
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(inside..inside, cx))
    });
    let h = heights(cx, &f);
    assert!(
        h[1..4].iter().all(|&l| l > 0. && l < 40.),
        "as written: {h:?}"
    );
    assert_eq!(point_at(cx, &f, 0).1, top, "the line above stays");
}

#[gpui_kit::test]
fn a_formula_in_the_text_takes_its_sources_place(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "x $\\frac{a}{b}$ y\naltro";
    let y = text.find(" y").unwrap() + 1;
    editor_with(cx, &f, text, text.len());
    let drawn = (heights(cx, &f)[0], point_at(cx, &f, y).0);
    // The cursor on the line: the formula as written, the line as tall as text.
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(1..1, cx))
    });
    let written = (heights(cx, &f)[0], point_at(cx, &f, y).0);
    assert!(
        drawn.0 > written.0,
        "a fraction makes its line taller: {drawn:?} {written:?}"
    );
    assert!(
        drawn.1 < written.1,
        "narrower than its source: {drawn:?} {written:?}"
    );
}

#[gpui_kit::test]
fn a_mermaid_fence_is_its_diagram_once_drawn(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "```mermaid\nflowchart LR\n  A[Uno] --> B[Due]\n```\nfine";
    editor_with(cx, &f, text, text.len());
    // Drawn in the background, then shown.
    cx.run_until_parked();
    let h = heights(cx, &f);
    assert!(h[0] > 40., "the diagram on the fence's line: {h:?}");
    assert_eq!((h[1], h[2], h[3]), (0., 0., 0.), "{h:?}");
    // The cursor in the fence: the code.
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(15..15, cx))
    });
    let h = heights(cx, &f);
    assert!(
        h[..4].iter().all(|&l| l > 0. && l < 40.),
        "as written: {h:?}"
    );
}

#[gpui_kit::test]
fn a_diagram_written_with_the_cursor_in_it_is_drawn_once_it_leaves(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "```mermaid\nflowchart LR\n  A[Uno] --> B[Due]\n```\nfine";
    editor_with(cx, &f, text, 15);
    cx.run_until_parked();
    assert!(heights(cx, &f)[0] < 40., "not drawn while written");
    let end = text.len();
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(end..end, cx))
    });
    frame(cx, &f);
    cx.run_until_parked();
    assert!(heights(cx, &f)[0] > 40., "drawn once the cursor left");
}

#[gpui_kit::test]
fn what_cannot_be_drawn_stays_as_written(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "```mermaid\nnot a diagram\n```\n$$\n\\frac{a}{\n$$\nfine";
    editor_with(cx, &f, text, text.len());
    cx.run_until_parked();
    let h = heights(cx, &f);
    assert!(h[..6].iter().all(|&l| l > 0. && l < 40.), "{h:?}");
}

#[gpui_kit::test]
fn headings_are_taller_the_higher_their_level(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(
        cx,
        &f,
        "testo\n# Uno\n## Due\n### Tre\n###### Sei\n```\n# codice\n```",
        0,
    );
    let h = heights(cx, &f);
    let text = h[0];
    assert!(h[1] > h[2] && h[2] > h[3], "H1 > H2 > H3: {h:?}");
    assert!(h[3] > text, "a Heading is taller than text: {h:?}");
    assert_eq!(h[6], text, "a # in a code block is no Heading: {h:?}");
}

#[gpui_kit::test]
fn typing_a_hash_and_space_makes_a_heading_at_once(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "Titolo\naltro", 0);
    let before = heights(cx, &f);
    type_in_editor(cx, &f, "# ");
    let after = heights(cx, &f);
    assert!(after[0] > before[0], "{before:?} → {after:?}");
    assert_eq!(after[1], before[1], "the other line keeps its height");
    press(cx, &f, "backspace backspace");
    assert_eq!(heights(cx, &f)[0], before[0]);
}

#[gpui_kit::test]
fn up_and_down_across_a_heading_keep_the_x(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "abcdefgh\n# abcdefghijkl\nabcdefgh";
    editor_with(cx, &f, text, 6);
    press(cx, &f, "down");
    let on_heading = editor_state(cx, &f).1;
    assert!(
        (9..24).contains(&on_heading),
        "on the Heading: {on_heading}"
    );
    press(cx, &f, "down");
    assert_eq!(
        editor_state(cx, &f).1,
        24 + 6,
        "back under the same x below"
    );
    press(cx, &f, "up up");
    assert_eq!(editor_state(cx, &f).1, 6);
}

#[gpui_kit::test]
fn opening_a_code_block_above_a_heading_draws_it_as_code(cx: &mut TestAppContext) {
    // The Heading's own text does not change: only its style does.
    let f = fixture(cx);
    // Two backticks are no fence; a third, typed on the same line, opens one.
    editor_with(cx, &f, "``\n# Titolo\nfine", 0);
    let before = heights(cx, &f);
    assert!(before[1] > before[2]);
    type_in_editor(cx, &f, "`");
    let after = heights(cx, &f);
    assert_eq!(
        after[1], after[2],
        "the Heading is inside the code block now: {after:?}"
    );
}

fn caret_at(cx: &mut TestAppContext, f: &Fixture, offset: usize) -> (f32, f32) {
    frame(cx, f);
    app(cx, f, |a, _, cx| {
        let b = a.editor().read(cx).caret_bounds(offset).expect("a layout");
        (f32::from(b.origin.x), f32::from(b.origin.y))
    })
}

#[gpui_kit::test]
fn heading_marks_are_hidden_off_the_cursor_line_and_shown_on_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    // "## Titolo": its text starts at 3.
    editor_with(cx, &f, "## Titolo\ntesto", 10);
    let left = caret_at(cx, &f, 10).0;
    assert_eq!(
        caret_at(cx, &f, 3).0,
        left,
        "the Heading's text starts at the left edge"
    );
    assert_eq!(caret_at(cx, &f, 0).0, left);
    press(cx, &f, "up");
    assert_eq!(
        editor_state(cx, &f).1,
        3,
        "↑ lands before the first letter, after the marks"
    );
    assert!(caret_at(cx, &f, 3).0 > left, "on its line, the `## ` shows");
    press(cx, &f, "down");
    assert_eq!(
        caret_at(cx, &f, 3).0,
        left,
        "and hides again when the cursor leaves"
    );
}

#[gpui_kit::test]
fn showing_marks_never_moves_the_lines_above_the_cursor(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "# Uno\ntesto lungo\n## Due\naltro\n### Tre\nfine";
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    editor_with(cx, &f, text, text.len());
    let tops = |cx: &mut TestAppContext| -> Vec<f32> {
        starts.iter().map(|&o| caret_at(cx, &f, o).1).collect()
    };
    let mut before = tops(cx);
    // Up through every line: the lines above the cursor stay where they were.
    for line in (0..starts.len() - 1).rev() {
        press(cx, &f, "up");
        let now = tops(cx);
        assert_eq!(now[..line], before[..line], "moving onto line {line}");
        before = now;
    }
}

// ---- Mouse ----

fn mouse_down(cx: &mut TestAppContext, f: &Fixture, at: (f32, f32), count: usize, shift: bool) {
    let modifiers = gpui_kit::Modifiers {
        shift,
        ..Default::default()
    };
    mouse_down_with(cx, f, at, count, modifiers);
}

fn mouse_down_with(
    cx: &mut TestAppContext,
    f: &Fixture,
    at: (f32, f32),
    count: usize,
    modifiers: gpui_kit::Modifiers,
) {
    use gpui_kit::{MouseButton, MouseDownEvent, PlatformInput};
    ui(cx, f, |window, cx| {
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: gpui_kit::point(px(at.0), px(at.1)),
                modifiers,
                click_count: count,
                first_mouse: false,
            }),
            cx,
        );
    });
    frame(cx, f);
}

fn mouse_move(cx: &mut TestAppContext, f: &Fixture, at: (f32, f32)) {
    use gpui_kit::{MouseButton, MouseMoveEvent, PlatformInput};
    ui(cx, f, |window, cx| {
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: gpui_kit::point(px(at.0), px(at.1)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Default::default(),
            }),
            cx,
        );
    });
    frame(cx, f);
}

fn mouse_up(cx: &mut TestAppContext, f: &Fixture, at: (f32, f32)) {
    use gpui_kit::{MouseButton, MouseUpEvent, PlatformInput};
    ui(cx, f, |window, cx| {
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: gpui_kit::point(px(at.0), px(at.1)),
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
    });
    frame(cx, f);
}

fn click(cx: &mut TestAppContext, f: &Fixture, at: (f32, f32), count: usize) {
    mouse_down(cx, f, at, count, false);
    mouse_up(cx, f, at);
}

/// A point just right of the caret at `offset`, halfway down its row.
fn point_at(cx: &mut TestAppContext, f: &Fixture, offset: usize) -> (f32, f32) {
    frame(cx, f);
    app(cx, f, |a, _, cx| {
        let b = a.editor().read(cx).caret_bounds(offset).expect("a layout");
        (
            f32::from(b.origin.x) + 1.,
            f32::from(b.origin.y + b.size.height / 2.),
        )
    })
}

fn pane(cx: &mut TestAppContext, f: &Fixture) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    ui(cx, f, |window, _| window.find("editor-pane").bounds())
}

fn selection(cx: &mut TestAppContext, f: &Fixture) -> std::ops::Range<usize> {
    app(cx, f, |a, _, cx| a.editor().read(cx).selected_range())
}

#[gpui_kit::test]
fn a_click_on_a_heading_lands_before_the_letter_clicked(cx: &mut TestAppContext) {
    let f = fixture(cx);
    // Off the cursor's line, "## " is hidden; the click on "t" of "Titolo"
    // shows it, and the cursor is still before that "t".
    editor_with(cx, &f, "## Titolo\ntesto", 12);
    let t = "## Ti".len();
    let at = point_at(cx, &f, t);
    click(cx, &f, at, 1);
    assert_eq!(editor_state(cx, &f).1, t);
}

#[gpui_kit::test]
fn a_click_past_a_line_or_below_the_text_goes_to_its_end(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "corta\nseconda riga\nfine", 0);
    let (_, y) = point_at(cx, &f, 0);
    let right = f32::from(pane(cx, &f).right()) - 10.;
    click(cx, &f, (right, y), 1);
    assert_eq!(editor_state(cx, &f).1, "corta".len());
    let (x, y) = point_at(cx, &f, "corta\nseconda riga\nfi".len());
    click(cx, &f, (x, y + 300.), 1);
    let (text, cursor) = editor_state(cx, &f);
    assert_eq!(cursor, text.len());
}

#[gpui_kit::test]
fn a_click_on_a_wrapped_row_lands_on_that_row(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let long = "parola ".repeat(200);
    editor_with(cx, &f, &long, 0);
    press(cx, &f, "down");
    let second_row = editor_state(cx, &f).1;
    press(cx, &f, "cmd-up");
    let at = point_at(cx, &f, second_row + 3);
    click(cx, &f, at, 1);
    assert_eq!(editor_state(cx, &f).1, second_row + 3);
}

#[gpui_kit::test]
fn double_and_triple_clicks_select_a_word_and_a_line(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "uno perché tre\nseconda", 0);
    let at = point_at(cx, &f, "uno per".len());
    click(cx, &f, at, 2);
    assert_eq!(selection(cx, &f), 4..4 + "perché".len());
    click(cx, &f, at, 3);
    assert_eq!(selection(cx, &f), 0.."uno perché tre\n".len());
}

#[gpui_kit::test]
fn drag_and_shift_click_select(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "uno due tre\nquattro", 0);
    let from = point_at(cx, &f, 4);
    let to = point_at(cx, &f, 7);
    mouse_down(cx, &f, from, 1, false);
    mouse_move(cx, &f, to);
    mouse_up(cx, &f, to);
    assert_eq!(selection(cx, &f), 4..7);
    let further = point_at(cx, &f, "uno due tre\nquat".len());
    mouse_down(cx, &f, further, 1, true);
    mouse_up(cx, &f, further);
    assert_eq!(selection(cx, &f), 4.."uno due tre\nquat".len());
}

#[gpui_kit::test]
fn dragging_below_the_view_scrolls_and_extends_the_selection(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text: String = (0..300).map(|i| format!("Riga {i}\n")).collect();
    editor_with(cx, &f, &text, 0);
    let start = point_at(cx, &f, 0);
    mouse_down(cx, &f, start, 1, false);
    let below = (start.0, f32::from(pane(cx, &f).bottom()) + 10.);
    mouse_move(cx, &f, below);
    let first = selection(cx, &f).end;
    for _ in 0..20 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(16));
        cx.run_until_parked();
        frame(cx, &f);
    }
    let scrolled = app(cx, &f, |a, _, cx| {
        f32::from(-a.editor().read(cx).scroll_offset().y)
    });
    assert!(scrolled > 0., "the view scrolled down");
    assert!(selection(cx, &f).end > first, "the selection grew with it");
    mouse_up(cx, &f, below);
    let after_up = scrolled;
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    let now = app(cx, &f, |a, _, cx| {
        f32::from(-a.editor().read(cx).scroll_offset().y)
    });
    assert_eq!(now, after_up, "and stops when the button is released");
}

// ---- The test note (tests/fixtures/rendering-test.md) ----

const RENDERING: &str = include_str!("fixtures/rendering-test.md");

#[gpui_kit::test]
fn walking_down_the_test_note_never_moves_the_lines_above(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let starts: Vec<usize> = std::iter::once(0)
        .chain(RENDERING.match_indices('\n').map(|(i, _)| i + 1))
        .filter(|&o| o < RENDERING.len())
        .collect();
    editor_with(cx, &f, RENDERING, 0);
    let blocks: Vec<std::ops::Range<usize>> =
        noteki::core::editor::figures::figure_blocks(&noteki::core::markdown::lines(RENDERING))
            .into_iter()
            .map(|b| b.lines.start + 1..b.lines.end)
            .collect();
    let mut tops: Vec<f32> = Vec::new();
    for line in 0..starts.len() {
        // The top of every line up to this one, in the text (the view scrolls
        // to follow the cursor), the cursor on this one.
        frame(cx, &f);
        let all: Vec<f32> = app(cx, &f, |a, _, cx| {
            let ed = a.editor().read(cx);
            let scrolled = -ed.scroll_offset().y;
            starts
                .iter()
                .map(|&o| f32::from(ed.caret_bounds(o).unwrap().origin.y + scrolled))
                .collect()
        });
        let now = all[..line].to_vec();
        // The line the cursor left may change height (SPEC): a block drawn as
        // one figure is one line, folded again as the cursor leaves it.
        let left = blocks
            .iter()
            .find(|b| line > 0 && b.contains(&(line - 1)))
            .cloned()
            .unwrap_or(line..line);
        let moved = now
            .iter()
            .zip(&tops)
            .enumerate()
            .any(|(i, (a, b))| !left.contains(&i) && (a - b).abs() > 0.5); // the scroll is rounded to pixels
        assert!(
            !moved,
            "the cursor came onto line {line}: {now:?} vs {tops:?}"
        );
        tops = now;
        tops.push(all[line]);
        press(cx, &f, "down");
        // ↓ moves by wrapped row: put the cursor at the next line's start.
        app(cx, &f, |a, _, cx| {
            let next = starts.get(line + 1).copied().unwrap_or(RENDERING.len());
            a.editor()
                .clone()
                .update(cx, |ed, cx| ed.set_selected_range(next..next, cx))
        });
    }
}

#[gpui_kit::test]
fn emphasis_marks_are_hidden_off_the_element_and_shown_in_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "Questo testo è **in grassetto**.\naltro";
    let open = text.find("**").unwrap();
    editor_with(cx, &f, text, text.len());
    // Off the element, the `**` takes no room: "è " is followed by "in".
    assert_eq!(caret_at(cx, &f, open).0, caret_at(cx, &f, open + 2).0);
    // The cursor in the bold shows its marks.
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(open + 4..open + 4, cx))
    });
    assert!(caret_at(cx, &f, open + 2).0 > caret_at(cx, &f, open).0);
}

#[gpui_kit::test]
fn a_rule_keeps_its_height_with_the_cursor_on_it_or_not(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "sopra\n\n---\n\nsotto";
    editor_with(cx, &f, text, 0);
    let off = heights(cx, &f);
    let rule = text.find("---").unwrap();
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(rule..rule, cx))
    });
    assert_eq!(heights(cx, &f), off);
}

#[gpui_kit::test]
fn a_quote_hides_its_marks_and_indents_by_its_depth(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "testo\n> uno\n> > due";
    editor_with(cx, &f, text, 0);
    let left = caret_at(cx, &f, 0).0;
    let one = caret_at(cx, &f, text.find("uno").unwrap()).0;
    let two = caret_at(cx, &f, text.find("due").unwrap()).0;
    assert!(
        one > left && two > one,
        "indented by depth: {left} {one} {two}"
    );
    // On its line the `> ` shows, after the bar's indent.
    let start = text.find("> uno").unwrap();
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(start..start, cx))
    });
    assert!(caret_at(cx, &f, start + 2).0 > caret_at(cx, &f, start).0);
    assert_eq!(
        caret_at(cx, &f, start).0,
        one,
        "the text keeps the bar's indent"
    );
}

#[gpui_kit::test]
fn list_items_are_indented_and_wrap_under_their_text(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let long = "parola ".repeat(60);
    let text = format!("testo\n- uno\n  - sotto\n- {long}");
    editor_with(cx, &f, &text, 0);
    let left = caret_at(cx, &f, 0).0;
    let uno = caret_at(cx, &f, text.find("uno").unwrap()).0;
    let sotto = caret_at(cx, &f, text.find("sotto").unwrap()).0;
    assert!(uno > left && sotto > uno, "{left} {uno} {sotto}");
    // The long item's second row starts under its text, not under the bullet.
    let item = text.rfind("- ").unwrap() + 2;
    let (x0, y0) = caret_at(cx, &f, item);
    frame(cx, &f);
    let carets: Vec<(f32, f32)> = app(cx, &f, |a, _, cx| {
        let ed = a.editor().read(cx);
        (item..=text.len())
            .filter(|&o| text.is_char_boundary(o))
            .map(|o| {
                let b = ed.caret_bounds(o).unwrap();
                (f32::from(b.origin.x), f32::from(b.origin.y))
            })
            .collect()
    });
    let y1 = carets
        .iter()
        .map(|c| c.1)
        .find(|&y| y > y0)
        .expect("the item wraps");
    let row_left = carets
        .iter()
        .filter(|c| c.1 == y1)
        .map(|c| c.0)
        .fold(f32::MAX, f32::min);
    assert!(
        (row_left - x0).abs() < 1.,
        "second row at {row_left}, text at {x0}"
    );
}

#[gpui_kit::test]
fn a_click_on_a_checkbox_toggles_the_task_and_keeps_the_cursor(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "testo\n- [ ] da fare\n- [x] fatto";
    editor_with(cx, &f, text, 2);
    let left = caret_at(cx, &f, 0).0;
    let checkbox = |cx: &mut TestAppContext, line_start: usize| {
        frame(cx, &f);
        let b = app(cx, &f, |a, _, cx| {
            a.editor().read(cx).caret_bounds(line_start + 6).unwrap()
        });
        (left + 9., f32::from(b.origin.y + b.size.height / 2.))
    };
    let first = text.find("- [ ]").unwrap();
    let at = checkbox(cx, first);
    let hand = |cx: &mut TestAppContext, at: (f32, f32)| {
        mouse_move(cx, &f, at);
        app(cx, &f, |a, _, cx| a.editor().read(cx).shows_pointing_hand())
    };
    assert!(hand(cx, at), "the pointing hand over a checkbox");
    let words = point_at(cx, &f, first + 8);
    assert!(!hand(cx, words), "the I-beam over its text");
    click(cx, &f, at, 1);
    assert_eq!(
        editor_state(cx, &f),
        (text.replace("- [ ] da", "- [x] da"), 2)
    );
    assert_eq!(status(cx, &f), "Edited");
    let second = text.find("- [x] fatto").unwrap();
    let at = checkbox(cx, second);
    click(cx, &f, at, 1);
    assert!(editor_state(cx, &f).0.ends_with("- [ ] fatto"));
}

#[gpui_kit::test]
fn a_code_block_shows_its_fences_only_while_the_cursor_is_in_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "testo\n```swift\nlet a = 1\nprint(a)\n```\nfine";
    let open_end = text.find("swift").unwrap() + "swift".len();
    let close_end = text.rfind("```").unwrap() + 3;
    editor_with(cx, &f, text, 0);
    let out = heights(cx, &f);
    let hidden_open = caret_at(cx, &f, open_end).0;
    let hidden_close = caret_at(cx, &f, close_end).0;
    // Into the block's code: both fences show, nothing changes height.
    let body = text.find("print").unwrap();
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(body..body, cx))
    });
    assert_eq!(heights(cx, &f), out);
    assert!(
        caret_at(cx, &f, open_end).0 > hidden_open,
        "the opening fence shows"
    );
    assert!(
        caret_at(cx, &f, close_end).0 > hidden_close,
        "the closing fence shows"
    );
    // Out again: hidden.
    press(cx, &f, "cmd-down");
    assert_eq!(caret_at(cx, &f, open_end).0, hidden_open);
}

#[gpui_kit::test]
fn a_click_on_a_wikilink_opens_its_note_and_cmd_click_a_new_tab(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "Vai a [[Reading list]] ora";
    editor_with(cx, &f, text, 0);
    let at = point_at(cx, &f, text.find("Reading").unwrap() + 3);
    let tabs = app(cx, &f, |a, _, _| a.tabs().len());
    mouse_down_with(
        cx,
        &f,
        at,
        1,
        // ⌘ on the Mac, Ctrl on Linux.
        gpui_kit::Modifiers {
            platform: cfg!(target_os = "macos"),
            control: !cfg!(target_os = "macos"),
            ..Default::default()
        },
    );
    mouse_up(cx, &f, at);
    assert_eq!(
        app(cx, &f, |a, _, _| a.tabs().len()),
        tabs + 1,
        "⌘-click: a new Tab"
    );
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)),
        Some("Reading list.md".into())
    );
    // A plain click opens it in the current Tab.
    editor_with(cx, &f, text, 0);
    let at = point_at(cx, &f, text.find("Reading").unwrap() + 3);
    let tabs = app(cx, &f, |a, _, _| a.tabs().len());
    click(cx, &f, at, 1);
    assert_eq!(app(cx, &f, |a, _, _| a.tabs().len()), tabs);
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)),
        Some("Reading list.md".into())
    );
}

#[gpui_kit::test]
fn a_click_on_a_link_opens_its_url_unless_the_cursor_is_in_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "Visita [GitHub](https://github.com) oggi";
    let label = text.find("GitHub").unwrap();
    editor_with(cx, &f, text, 0);
    let at = point_at(cx, &f, label + 2);
    click(cx, &f, at, 1);
    assert_eq!(cx.opened_url(), Some("https://github.com".to_string()));
    assert_eq!(editor_state(cx, &f).1, 0, "the cursor did not move");
    // With the cursor in the link (its marks showing), a click only moves it.
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(label..label, cx))
    });
    let at = point_at(cx, &f, label + 4);
    click(cx, &f, at, 1);
    assert_eq!(editor_state(cx, &f).1, label + 4);
}

#[gpui_kit::test]
fn an_image_embed_is_drawn_as_the_image_and_shows_its_source_with_the_cursor(
    cx: &mut TestAppContext,
) {
    let f = fixture(cx);
    let text = "testo\n![[noteki.png]]\n![[manca.png]]\nfine";
    editor_with(cx, &f, text, 0);
    let off = heights(cx, &f);
    assert!(off[1] > off[0] * 3., "the image's height: {off:?}");
    assert_eq!(off[2], off[0], "a missing image stays one line of source");
    // The cursor onto the image's line: its source shows above the image;
    // the line above does not move.
    let top0 = caret_at(cx, &f, 0).1;
    press(cx, &f, "down");
    let on = heights(cx, &f);
    assert!(on[1] > off[1], "source row added: {off:?} → {on:?}");
    assert_eq!(caret_at(cx, &f, 0).1, top0);
    let line = text.find("![[").unwrap();
    let cursor = editor_state(cx, &f).1;
    assert!(
        (line..=line + "![[noteki.png]]".len()).contains(&cursor),
        "{cursor}"
    );
}

#[gpui_kit::test]
fn a_table_is_drawn_as_a_grid_in_place(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "testo\n| Nome | Tipo | Stato |\n| :--- | :---: | ---: |\n| Markdown | Testo | OK |\n| Swift | Codice | TODO |\nfine";
    let at = |s: &str| text.find(s).unwrap();
    editor_with(cx, &f, text, 0);
    let h = heights(cx, &f);
    assert!(
        [1, 3, 4].iter().all(|&i| h[i] == h[0]),
        "every row one line: {h:?}"
    );
    assert!(h[2] < h[0] / 4., "the delimiter row is only a rule: {h:?}");
    // Left: the cells start together; right: they end together; centre: their
    // middles meet.
    assert_eq!(
        caret_at(cx, &f, at("Markdown")).0,
        caret_at(cx, &f, at("Swift")).0
    );
    assert_eq!(
        caret_at(cx, &f, at("OK") + 2).0,
        caret_at(cx, &f, at("TODO") + 4).0
    );
    let mid = |cx: &mut TestAppContext, s: &str| {
        (caret_at(cx, &f, at(s)).0 + caret_at(cx, &f, at(s) + s.len()).0) / 2.
    };
    assert!((mid(cx, "Testo") - mid(cx, "Codice")).abs() < 1.);
    // The cursor's row stays in the grid: its cells in their columns.
    let cell = at("Markdown") + 2;
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(cell..cell, cx))
    });
    assert_eq!(
        caret_at(cx, &f, at("Markdown")).0,
        caret_at(cx, &f, at("Swift")).0,
        "the row being edited keeps its columns"
    );
    assert_eq!(heights(cx, &f), h, "nothing changes height");
}

#[gpui_kit::test]
fn down_and_up_go_to_the_same_place_in_the_cell_below_and_above(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "testo\n| Nome | Tipo | Stato |\n| :--- | :---: | ---: |\n| Markdown | Testo | OK |\n| Swift | Codice | TODO |\nfine";
    let at = |s: &str| text.find(s).unwrap();
    editor_with(cx, &f, text, at("Nome") + 2);
    let cursor = |cx: &mut TestAppContext| app(cx, &f, |a, _, cx| a.editor().read(cx).cursor());
    press(cx, &f, "down");
    frame(cx, &f);
    assert_eq!(
        cursor(cx),
        at("Markdown") + 2,
        "from the header row, over the rule"
    );
    press(cx, &f, "down");
    frame(cx, &f);
    assert_eq!(cursor(cx), at("Swift") + 2);
    press(cx, &f, "up");
    frame(cx, &f);
    assert_eq!(cursor(cx), at("Markdown") + 2);
    press(cx, &f, "up");
    frame(cx, &f);
    assert_eq!(cursor(cx), at("Nome") + 2);
}

#[gpui_kit::test]
fn down_leaves_a_row_whose_other_cell_wraps_for_the_row_below(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let long = "una dipendenza lunga che va a capo nella sua colonna ".repeat(4);
    let text = format!(
        "| Nome | Dipende da | Fine |\n| --- | --- | --- |\n| Collaudo | {long}| x |\n| Rilascio | breve | y |\nfine"
    );
    let at = |s: &str| text.find(s).unwrap();
    editor_with(cx, &f, &text, at("Collaudo") + 3);
    let cursor = |cx: &mut TestAppContext| app(cx, &f, |a, _, cx| a.editor().read(cx).cursor());
    press(cx, &f, "down");
    frame(cx, &f);
    assert_eq!(
        cursor(cx),
        at("Rilascio") + 3,
        "the row below, not the next wrapped row"
    );
    press(cx, &f, "up");
    frame(cx, &f);
    assert_eq!(cursor(cx), at("Collaudo") + 3);
}

#[gpui_kit::test]
fn down_stays_in_a_column_aligned_right_or_centred(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "| Nome | Tipo | Stato lungo |\n| :--- | :---: | ---: |\n| Markdown | Testo | OK |\n| Swift | Codice | TODO |\nfine";
    let at = |s: &str| text.find(s).unwrap();
    let cursor = |cx: &mut TestAppContext| app(cx, &f, |a, _, cx| a.editor().read(cx).cursor());
    // The header's x is left of the short text aligned right below it.
    editor_with(cx, &f, text, at("Stato") + 1);
    press(cx, &f, "down");
    frame(cx, &f);
    let ok = at("OK");
    assert!(
        (ok..=ok + 2).contains(&cursor(cx)),
        "in OK, not Testo: {}",
        cursor(cx)
    );
    editor_with(cx, &f, text, at("Tipo"));
    press(cx, &f, "down");
    frame(cx, &f);
    let testo = at("Testo");
    assert!(
        (testo..=testo + 5).contains(&cursor(cx)),
        "in Testo: {}",
        cursor(cx)
    );
}

#[gpui_kit::test]
fn a_long_cell_being_edited_shows_all_its_text_in_its_column(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let long =
        "PROGETTO TABLEAU PER REPORTISTICA SINISTRI E ATTIVITÀ DI CONTROLLO DI GESTIONE ".repeat(3);
    let text = format!(
        "| Campo | Valore |\n| --- | --- |\n| Titolo | {long}|\n| Data | 31/03/2026 |\nfine"
    );
    let at = |s: &str| text.find(s).unwrap();
    editor_with(cx, &f, &text, text.len());
    let h = heights(cx, &f);
    assert_eq!(
        h[2], h[0],
        "cut with an ellipsis while the cursor is elsewhere"
    );
    let end = at(long.trim_end()) + long.trim_end().len();
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(end..end, cx))
    });
    let edited = heights(cx, &f);
    assert!(edited[2] > h[0] * 1.5, "wrapped in its column: {edited:?}");
    let (start_x, start_y) = caret_at(cx, &f, at(long.trim_end()));
    let (end_x, end_y) = caret_at(cx, &f, end);
    assert!(end_y > start_y, "the end on a row below");
    let column = caret_at(cx, &f, at("31/03")).0;
    assert!((start_x - column).abs() < 1., "in the Valore column");
    assert!(end_x >= column, "never left of its column");
    // Typing goes into the cell; leaving the row cuts it again.
    type_in_editor(cx, &f, "!");
    assert!(editor_state(cx, &f).0.contains("GESTIONE!"));
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(0..0, cx))
    });
    assert_eq!(heights(cx, &f)[2], h[0]);
}

// ---- Undo ----

#[gpui_kit::test]
fn cmd_z_undoes_a_run_of_typing_and_shift_cmd_z_redoes_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "uno", 3);
    type_in_editor(cx, &f, " due");
    press(cx, &f, "left");
    type_in_editor(cx, &f, "X");
    assert_eq!(editor_state(cx, &f).0, "uno duXe");
    press(cx, &f, "cmd-z");
    assert_eq!(editor_state(cx, &f), ("uno due".into(), 6));
    press(cx, &f, "cmd-z");
    assert_eq!(editor_state(cx, &f), ("uno".into(), 3));
    press(cx, &f, "cmd-shift-z");
    assert_eq!(editor_state(cx, &f).0, "uno due");
    assert_eq!(status(cx, &f), "Edited");
}

#[gpui_kit::test]
fn each_tab_keeps_its_own_undo(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    let ideas = app(cx, &f, |a, _, cx| a.editor_text(cx));
    type_in_editor(cx, &f, "Idea ");
    app(cx, &f, |a, w, cx| {
        a.open_path("Reading list.md", OpenIn::NewTab, w, cx)
    });
    type_in_editor(cx, &f, "Libro ");
    app(cx, &f, |a, w, cx| a.activate_tab(0, w, cx));
    app(cx, &f, |a, w, cx| {
        a.editor().clone().update(cx, |ed, cx| ed.focus(w, cx))
    });
    press(cx, &f, "cmd-z");
    assert_eq!(app(cx, &f, |a, _, cx| a.editor_text(cx)), ideas);
    press(cx, &f, "cmd-z");
    assert_eq!(
        app(cx, &f, |a, _, cx| a.editor_text(cx)),
        ideas,
        "nothing else to undo here"
    );
}

#[gpui_kit::test]
fn a_checkbox_click_is_undone_on_its_own(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "testo\n- [ ] da fare";
    editor_with(cx, &f, text, 2);
    type_in_editor(cx, &f, "X");
    let left = caret_at(cx, &f, 0).0;
    let b = {
        frame(cx, &f);
        app(cx, &f, |a, _, cx| {
            a.editor()
                .read(cx)
                .caret_bounds(text.len() + 1 - 4)
                .unwrap()
        })
    };
    click(
        cx,
        &f,
        (left + 9., f32::from(b.origin.y + b.size.height / 2.)),
        1,
    );
    assert!(editor_state(cx, &f).0.ends_with("[x] da fare"));
    press(cx, &f, "cmd-z");
    assert_eq!(
        editor_state(cx, &f).0,
        "teXsto\n- [ ] da fare",
        "only the tick undone"
    );
}

// ---- Format commands ----

#[gpui_kit::test]
fn cmd_b_toggles_bold_on_the_selection_and_the_word_at_the_cursor(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "uno due tre", 5);
    press(cx, &f, "cmd-b");
    assert_eq!(editor_state(cx, &f).0, "uno **due** tre");
    press(cx, &f, "cmd-b");
    assert_eq!(editor_state(cx, &f).0, "uno due tre", "again, the marks go");
    press(cx, &f, "cmd-i cmd-z");
    assert_eq!(editor_state(cx, &f).0, "uno due tre", "one undo step");
}

#[gpui_kit::test]
fn cmd_number_makes_a_heading_and_cmd_enter_a_task(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "Titolo\ncomprare pane", 2);
    press(cx, &f, "cmd-2");
    assert_eq!(editor_state(cx, &f), ("## Titolo\ncomprare pane".into(), 5));
    press(cx, &f, "cmd-2");
    assert_eq!(editor_state(cx, &f).0, "Titolo\ncomprare pane");
    press(cx, &f, "down cmd-enter");
    assert_eq!(editor_state(cx, &f).0, "Titolo\n- [ ] comprare pane");
    press(cx, &f, "cmd-enter");
    assert_eq!(editor_state(cx, &f).0, "Titolo\n- [x] comprare pane");
    press(cx, &f, "cmd-] ");
    assert_eq!(editor_state(cx, &f).0, "Titolo\n\t- [x] comprare pane");
    press(cx, &f, "cmd-[");
    assert_eq!(editor_state(cx, &f).0, "Titolo\n- [x] comprare pane");
    // Each command one undo step: outdent, indent, tick.
    press(cx, &f, "cmd-z cmd-z cmd-z");
    assert_eq!(editor_state(cx, &f).0, "Titolo\n- [ ] comprare pane");
}

// ---- Find ----

fn find_status(cx: &mut TestAppContext, f: &Fixture) -> String {
    frame(cx, f);
    ui(cx, f, |window, _| {
        window
            .find("find-status")
            .label()
            .unwrap_or_default()
            .to_string()
    })
}

#[gpui_kit::test]
fn cmd_f_finds_the_word_at_the_cursor_and_cmd_g_goes_through_the_matches(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "nota uno, Nota due, notaio, nota tre";
    editor_with(cx, &f, text, 1);
    press(cx, &f, "cmd-f");
    assert_eq!(
        app(cx, &f, |a, _, cx| a.editor().read(cx).selected_range()),
        0..4
    );
    assert_eq!(find_status(cx, &f), "1 of 4");
    press(cx, &f, "cmd-g");
    assert_eq!(
        app(cx, &f, |a, _, cx| a.editor().read(cx).selected_range()),
        10..14
    );
    press(cx, &f, "cmd-shift-g cmd-shift-g");
    assert_eq!(
        app(cx, &f, |a, _, cx| a.editor().read(cx).selected_range()),
        28..32,
        "previous wraps to the last"
    );
    ui(cx, &f, |w, cx| w.click("find-word", cx));
    assert_eq!(find_status(cx, &f), "3 of 3", "whole words: not notaio");
    press(cx, &f, "escape");
    assert!(
        ui(cx, &f, |w, _| w.try_find("find-bar").is_none()),
        "Esc closes the bar"
    );
    type_in_editor(cx, &f, "X");
    assert!(
        editor_state(cx, &f).0.contains('X'),
        "the text has the focus again"
    );
}

#[gpui_kit::test]
fn replace_all_is_one_undo_step(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "uno due uno tre uno", 0);
    press(cx, &f, "cmd-f");
    ui(cx, &f, |w, _| w.find("find-bar").bounds()); // the bar is drawn
                                                    // Typing in the find field: the query (it was seeded with "uno").
    app(cx, &f, |a, w, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.replace_with_for_test("1", w, cx))
    });
    ui(cx, &f, |w, cx| w.click("replace-all", cx));
    assert_eq!(editor_state(cx, &f).0, "1 due 1 tre 1");
    app(cx, &f, |a, w, cx| {
        a.editor().clone().update(cx, |ed, cx| ed.focus(w, cx))
    });
    press(cx, &f, "cmd-z");
    assert_eq!(editor_state(cx, &f).0, "uno due uno tre uno");
}

#[gpui_kit::test]
fn alt_cmd_f_opens_find_with_the_keyboard_in_replace(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "uno due uno", 1);
    press(cx, &f, "alt-cmd-f");
    frame(cx, &f);
    // The query is the word at the cursor; what is typed goes to Replace.
    ui(cx, &f, |w, cx| w.input("1", cx));
    ui(cx, &f, |w, cx| w.click("replace-all", cx));
    assert_eq!(editor_state(cx, &f).0, "1 due 1");
}

#[gpui_kit::test]
fn cmd_d_selects_the_occurrences_and_typing_changes_them_all(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "uno due uno tre uno", 1);
    press(cx, &f, "cmd-d cmd-d cmd-d");
    type_in_editor(cx, &f, "1");
    assert_eq!(editor_state(cx, &f).0, "1 due 1 tre 1");
    press(cx, &f, "cmd-z");
    assert_eq!(
        editor_state(cx, &f).0,
        "uno due uno tre uno",
        "one undo step"
    );
    // Find's "All" does the same from the find bar.
    press(cx, &f, "cmd-f");
    ui(cx, &f, |w, cx| w.click("find-all", cx));
    type_in_editor(cx, &f, "U");
    assert_eq!(editor_state(cx, &f).0, "U due U tre U");
    press(cx, &f, "escape");
    type_in_editor(cx, &f, "!");
    assert_eq!(
        editor_state(cx, &f).0.matches('!').count(),
        1,
        "Esc: one selection again"
    );
}

#[gpui_kit::test]
fn cmd_plus_and_minus_change_the_text_size_and_cmd_0_resets_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "testo\naltro", 0);
    let normal = heights(cx, &f)[0];
    press(cx, &f, "cmd-= cmd-=");
    let larger = heights(cx, &f)[0];
    assert!(larger > normal, "{normal} → {larger}");
    let saved = std::fs::read_to_string(f.dir.join("settings.json")).unwrap();
    assert!(saved.contains("\"font_size\": 17"), "remembered: {saved}");
    press(cx, &f, "cmd--");
    assert!(heights(cx, &f)[0] < larger);
    press(cx, &f, "cmd-0");
    assert_eq!(heights(cx, &f)[0], normal);
}

// ---- Tabs and files ----

#[gpui_kit::test]
fn a_middle_click_closes_the_tab_under_it(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, MouseButton, MouseDownEvent, PlatformInput};
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::NewTab, w, cx)
    });
    app(cx, &f, |a, w, cx| {
        a.open_path("Reading list.md", OpenIn::NewTab, w, cx)
    });
    frame(cx, &f);
    let before = app(cx, &f, |a, _, _| a.tabs().len());
    let b = ui(cx, &f, |w, _| w.find(("tab-label", 1usize)).bounds());
    ui(cx, &f, |window, cx| {
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Middle,
                position: b.center(),
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
    });
    frame(cx, &f);
    let paths: Vec<String> = app(cx, &f, |a, _, _| {
        a.tabs().iter().map(|t| t.path.clone()).collect()
    });
    assert_eq!(paths.len(), before - 1);
    assert!(
        !paths.contains(&"Ideas.md".to_string()),
        "the middle-clicked Tab: {paths:?}"
    );
}

#[gpui_kit::test]
fn tab_menu_closes_the_others_and_those_to_the_right(cx: &mut TestAppContext) {
    let f = fixture(cx);
    for p in ["Ideas.md", "Reading list.md", "Welcome.md"] {
        app(cx, &f, |a, w, cx| a.open_path(p, OpenIn::NewTab, w, cx));
    }
    let n = app(cx, &f, |a, _, _| a.tabs().len());
    app(cx, &f, |a, w, cx| a.close_tabs_after(n - 2, w, cx));
    assert_eq!(app(cx, &f, |a, _, _| a.tabs().len()), n - 1);
    app(cx, &f, |a, w, cx| a.close_other_tabs(0, w, cx));
    assert_eq!(app(cx, &f, |a, _, _| a.tabs().len()), 1);
}

#[gpui_kit::test]
fn copy_path_writes_the_vault_path_or_the_full_one(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, _, cx| {
        a.copy_path("Daily/2026-11-01.md", false, cx)
    });
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()),
        Some("Daily/2026-11-01.md".to_string())
    );
    app(cx, &f, |a, _, cx| a.copy_path("Ideas.md", true, cx));
    let full = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert_eq!(full, f.vault.join("Ideas.md").to_string_lossy());
}

#[gpui_kit::test]
fn a_right_click_on_a_file_and_on_a_tab_opens_a_menu(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt;
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    frame(cx, &f);
    ui(cx, &f, |w, cx| {
        w.within("file-tree").right_click(("file", 5usize), cx)
    }); // Ideas.md, after the folders
    frame(cx, &f);
    assert!(
        ui(cx, &f, |w, _| w
            .try_find_by_label("Copy full path")
            .is_some()),
        "a menu on the file"
    );
    // "Make a copy" from the menu makes the copy.
    let files = || std::fs::read_dir(&f.vault).unwrap().count();
    let before = files();
    let item = ui(cx, &f, |w, _| {
        w.find_by_label("Make a copy").bounds().center()
    });
    click(cx, &f, (f32::from(item.x), f32::from(item.y)), 1);
    frame(cx, &f);
    assert_eq!(files(), before + 1);
    ui(cx, &f, |w, cx| w.right_click(("tab-label", 0usize), cx));
    frame(cx, &f);
    assert!(
        ui(cx, &f, |w, _| w.try_find_by_label("Close others").is_some()),
        "a menu on the Tab"
    );
}

#[gpui_kit::test]
fn the_mouse_side_buttons_and_cmd_alt_arrows_go_back_and_forward(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, MouseButton, MouseDownEvent, NavigationDirection, PlatformInput};
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    app(cx, &f, |a, w, cx| {
        a.open_path("Reading list.md", OpenIn::CurrentTab, w, cx)
    });
    frame(cx, &f);
    let active =
        |cx: &mut TestAppContext| app(cx, &f, |a, _, _| a.active_path().map(str::to_string));
    let side = |cx: &mut TestAppContext, dir| {
        let at = ui(cx, &f, |w, _| w.find("editor-pane").bounds().center());
        ui(cx, &f, |window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Navigate(dir),
                    position: at,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
        });
        frame(cx, &f);
    };
    side(cx, NavigationDirection::Back);
    assert_eq!(active(cx), Some("Ideas.md".into()));
    side(cx, NavigationDirection::Forward);
    assert_eq!(active(cx), Some("Reading list.md".into()));
    // From the editor too.
    app(cx, &f, |a, w, cx| {
        a.editor().clone().update(cx, |ed, cx| ed.focus(w, cx))
    });
    press(cx, &f, "cmd-alt-left");
    assert_eq!(active(cx), Some("Ideas.md".into()));
}

// ---- [[ completion ----

#[gpui_kit::test]
fn typing_double_brackets_offers_notes_and_return_writes_the_link(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "Vedi ", 5);
    type_in_editor(cx, &f, "[[Rea");
    frame(cx, &f);
    assert!(
        ui(cx, &f, |w, _| w.try_find("link-completion").is_some()),
        "the list opens"
    );
    press(cx, &f, "enter");
    assert_eq!(editor_state(cx, &f), ("Vedi [[Reading list]]".into(), 21));
    frame(cx, &f);
    assert!(
        ui(cx, &f, |w, _| w.try_find("link-completion").is_none()),
        "and closes"
    );
    // Esc closes it; a click into a link does not open it.
    type_in_editor(cx, &f, " [[Ide");
    press(cx, &f, "escape");
    frame(cx, &f);
    assert!(ui(cx, &f, |w, _| w.try_find("link-completion").is_none()));
    press(cx, &f, "enter");
    assert!(
        editor_state(cx, &f).0.ends_with("[[Ide\n"),
        "Return is a new line again"
    );
}

#[gpui_kit::test]
fn footnotes_setext_headings_and_callouts(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "Titolo\n===\n> [!tip] Consiglio\n> testo\nVedi[^1].\n\n[^1]: la nota";
    editor_with(cx, &f, text, text.len());
    let h = heights(cx, &f);
    assert!(h[0] > h[1], "the setext Heading is larger: {h:?}");
    let left = caret_at(cx, &f, text.find("Vedi").unwrap()).0;
    assert!(
        caret_at(cx, &f, text.find("testo").unwrap()).0 > left,
        "the callout's text is indented"
    );
    // A click on the reference goes to the definition.
    let at = point_at(cx, &f, text.find("[^1].").unwrap() + 2);
    click(cx, &f, at, 1);
    let cursor = editor_state(cx, &f).1;
    assert!(
        text[cursor..].starts_with(" la nota"),
        "at the definition: {cursor}"
    );
}

#[gpui_kit::test]
fn the_frontmatter_is_a_properties_table_until_the_cursor_enters_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "---\ntitle: Una nota\ndate: 2026-11-17\n---\ntesto";
    let at = |s: &str| text.find(s).unwrap();
    editor_with(cx, &f, text, text.len());
    let h = heights(cx, &f);
    let (title, date) = (
        caret_at(cx, &f, at("Una")).0,
        caret_at(cx, &f, at("2026")).0,
    );
    assert_eq!(title, date, "values in one column");
    // Into the Frontmatter: the YAML, nothing changes height.
    app(cx, &f, |a, _, cx| {
        a.editor()
            .clone()
            .update(cx, |ed, cx| ed.set_selected_range(5..5, cx))
    });
    assert_ne!(
        caret_at(cx, &f, at("Una")).0,
        caret_at(cx, &f, at("2026")).0
    );
    assert_eq!(heights(cx, &f), h);
    // A Note opens with the cursor after its Frontmatter.
    std::fs::write(f.vault.join("Props.md"), text).unwrap();
    app(cx, &f, |a, w, cx| {
        a.handle_fs_changes(&[f.vault.join("Props.md")], w, cx)
    });
    app(cx, &f, |a, w, cx| {
        a.open_path("Props.md", OpenIn::NewTab, w, cx)
    });
    assert_eq!(editor_state(cx, &f).1, at("testo"));
}

// ---- Pasted and dropped images ----

#[gpui_kit::test]
fn a_pasted_image_is_saved_next_to_the_note_and_embedded(cx: &mut TestAppContext) {
    use gpui_kit::{ClipboardItem, Image, ImageFormat};
    let f = fixture(cx);
    editor_with(cx, &f, "prima ", 6);
    let png = std::fs::read(f.vault.join("Media/noteki.png")).unwrap();
    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
        ImageFormat::Png,
        png,
    )));
    press(cx, &f, "cmd-v");
    let text = editor_state(cx, &f).0;
    assert!(text.starts_with("prima ![[Pasted image "), "{text}");
    let name = text.trim_start_matches("prima ![[").trim_end_matches("]]");
    assert!(
        f.vault.join(name).is_file(),
        "saved next to Ideas.md: {name}"
    );
}

#[gpui_kit::test]
fn paste_and_match_style_pastes_the_text_alone(cx: &mut TestAppContext) {
    use gpui_kit::{ClipboardItem, Image, ImageFormat};
    let f = fixture(cx);
    editor_with(cx, &f, "prima ", 6);
    cx.write_to_clipboard(ClipboardItem::new_string("**testo**".into()));
    press(cx, &f, "cmd-shift-v");
    assert_eq!(editor_state(cx, &f).0, "prima **testo**");
    // An image alone: nothing pasted, nothing saved.
    let png = std::fs::read(f.vault.join("Media/noteki.png")).unwrap();
    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
        ImageFormat::Png,
        png,
    )));
    press(cx, &f, "cmd-shift-v");
    assert_eq!(editor_state(cx, &f).0, "prima **testo**");
}

#[gpui_kit::test]
fn a_dropped_image_file_is_copied_next_to_the_note_and_embedded(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, PlatformInput};
    let f = fixture(cx);
    editor_with(cx, &f, "testo", 5);
    let source = f.dir.join("Schermata.png");
    std::fs::copy(f.vault.join("Media/noteki.png"), &source).unwrap();
    let at = point_at(cx, &f, 5);
    let position = gpui_kit::point(px(at.0), px(at.1));
    ui(cx, &f, |window, cx| {
        window.dispatch_event(
            PlatformInput::FileDrop(FileDropEvent::Entered {
                position,
                paths: ExternalPaths(vec![source.clone()].into()),
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::FileDrop(FileDropEvent::Submit { position }),
            cx,
        );
    });
    frame(cx, &f);
    assert_eq!(editor_state(cx, &f).0, "testo![[Schermata.png]]");
    assert!(f.vault.join("Schermata.png").is_file());
}

#[gpui_kit::test]
fn cmd_k_makes_a_link_and_cmd_slash_a_comment(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "vedi sito", 6);
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
        "https://example.com".into(),
    ));
    press(cx, &f, "cmd-k");
    assert_eq!(editor_state(cx, &f).0, "vedi [sito](https://example.com)");
    press(cx, &f, "cmd-/");
    assert_eq!(
        editor_state(cx, &f).0,
        "%%vedi [sito](https://example.com)%%"
    );
    press(cx, &f, "cmd-z cmd-z");
    assert_eq!(editor_state(cx, &f).0, "vedi sito");
}

// ---- Keyboard-only dialogs ----

#[gpui_kit::test]
fn quick_open_takes_the_keyboard_at_once(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "", 0);
    press(cx, &f, "cmd-o");
    frame(cx, &f);
    ui(cx, &f, |window, cx| window.input("Launch plan", cx));
    frame(cx, &f);
    press(cx, &f, "enter");
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)),
        Some("Projects/Launch plan.md".to_string())
    );
}

#[gpui_kit::test]
fn the_caret_stops_blinking_when_nothing_is_typed(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "testo", 5);
    type_in_editor(cx, &f, "a");
    let shown = |cx: &mut TestAppContext| app(cx, &f, |a, _, cx| a.editor().read(cx).caret_shown());
    let tick = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        shown(cx)
    };
    let first: Vec<bool> = (0..4).map(|_| tick(cx)).collect();
    assert!(first.contains(&false), "it blinks after typing: {first:?}");
    for _ in 0..30 {
        tick(cx);
    }
    let idle: Vec<bool> = (0..6).map(|_| tick(cx)).collect();
    assert!(
        idle.iter().all(|&s| s),
        "then stays on, drawing nothing: {idle:?}"
    );
    type_in_editor(cx, &f, "b");
    let again: Vec<bool> = (0..4).map(|_| tick(cx)).collect();
    assert!(
        again.contains(&false),
        "and blinks again at the next key: {again:?}"
    );
}

#[gpui_kit::test]
fn the_command_palette_takes_the_keyboard_at_once(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "", 0);
    let tabs = app(cx, &f, |a, _, _| a.tabs().len());
    press(cx, &f, "cmd-shift-p");
    frame(cx, &f);
    ui(cx, &f, |window, cx| window.input("Close tab", cx));
    frame(cx, &f);
    press(cx, &f, "enter");
    frame(cx, &f);
    assert_eq!(app(cx, &f, |a, _, _| a.tabs().len()), tabs - 1);
}

#[gpui_kit::test]
fn shift_cmd_slash_lists_the_shortcuts_in_the_palette(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "", 0);
    let tabs = app(cx, &f, |a, _, _| a.tabs().len());
    press(cx, &f, "cmd-?"); // ⇧⌘/, as macOS sends it
    frame(cx, &f);
    ui(cx, &f, |window, cx| window.input("Close tab", cx));
    frame(cx, &f);
    press(cx, &f, "enter");
    frame(cx, &f);
    assert_eq!(app(cx, &f, |a, _, _| a.tabs().len()), tabs - 1);
}

#[gpui_kit::test]
fn the_palette_runs_every_menu_command_on_the_note(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "- uno", 3);
    let run = |cx: &mut TestAppContext, what: &str| {
        press(cx, &f, "cmd-shift-p");
        frame(cx, &f);
        ui(cx, &f, |window, cx| window.input(what, cx));
        frame(cx, &f);
        press(cx, &f, "enter");
        frame(cx, &f);
    };
    // A Format command reaches the editor, as its menu item does.
    run(cx, "Numbered List");
    let text = app(cx, &f, |a, _, cx| a.editor().read(cx).text().to_string());
    assert_eq!(text, "1. uno");
    // The Format bar, from View, and back.
    run(cx, "Format Bar");
    assert!(app(cx, &f, |a, _, _| a.settings().show_format_bar));
    assert!(ui(cx, &f, |w, _| w.try_find("format-bar").is_some()));
    run(cx, "Format Bar");
    assert!(!app(cx, &f, |a, _, _| a.settings().show_format_bar));
    // And what only the palette has.
    run(cx, "Interface Size › Large");
    assert_eq!(
        app(cx, &f, |a, _, _| a.settings().interface_size),
        noteki::app::settings::InterfaceSize::Large
    );
}

#[gpui_kit::test]
fn every_menu_item_has_something_to_do_with_a_note_open(cx: &mut TestAppContext) {
    let f = fixture(cx);
    cx.update(noteki::app::set_app_menus); // Quit, Hide…: the app's own
    editor_with(cx, &f, "testo", 0);
    fn walk(menu: &gpui_kit::Menu, out: &mut Vec<(String, Box<dyn gpui_kit::Action>)>) {
        for item in &menu.items {
            match item {
                gpui_kit::MenuItem::Action { name, action, .. } => {
                    out.push((name.to_string(), action.boxed_clone()))
                }
                gpui_kit::MenuItem::Submenu(sub) => walk(sub, out),
                _ => {}
            }
        }
    }
    let mut all = Vec::new();
    for menu in noteki::app::app_menus(&Default::default()) {
        walk(&menu, &mut all);
    }
    let in_window: Vec<bool> = ui(cx, &f, |window, cx| {
        all.iter()
            .map(|(_, a)| window.is_action_available(a.as_ref(), cx))
            .collect()
    });
    let greyed: Vec<String> = cx.update(|cx| {
        all.iter()
            .zip(in_window)
            .filter(|((_, a), here)| !here && !cx.is_action_available(a.as_ref()))
            .map(|((n, _), _)| n.clone())
            .collect()
    });
    assert!(greyed.is_empty(), "greyed in the menus: {greyed:?}");
}

#[gpui_kit::test]
fn the_name_prompt_takes_the_keyboard_at_once(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "", 0);
    press(cx, &f, "cmd-n");
    frame(cx, &f);
    ui(cx, &f, |window, cx| window.input("Zeta", cx));
    frame(cx, &f);
    press(cx, &f, "enter");
    frame(cx, &f);
    assert!(f.vault.join("Zeta.md").exists());
}

#[gpui_kit::test]
fn shortcuts_work_as_soon_as_the_window_opens(cx: &mut TestAppContext) {
    let f = fixture(cx);
    press(cx, &f, "cmd-o");
    frame(cx, &f);
    ui(cx, &f, |window, cx| window.input("Launch plan", cx));
    frame(cx, &f);
    press(cx, &f, "enter");
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)),
        Some("Projects/Launch plan.md".to_string())
    );
    // With every Tab closed, the window still takes the shortcuts.
    let tabs = app(cx, &f, |a, _, _| a.tabs().len());
    for _ in 0..tabs {
        press(cx, &f, "cmd-w");
        frame(cx, &f);
    }
    assert_eq!(app(cx, &f, |a, _, _| a.tabs().len()), 0);
    press(cx, &f, "cmd-o");
    frame(cx, &f);
    ui(cx, &f, |window, cx| window.input("Ideas", cx));
    frame(cx, &f);
    press(cx, &f, "enter");
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)),
        Some("Ideas.md".to_string())
    );
}

#[gpui_kit::test]
fn a_search_result_line_opens_its_note_there(cx: &mut TestAppContext) {
    let f = fixture(cx);
    press(cx, &f, "cmd-shift-f");
    frame(cx, &f);
    ui(cx, &f, |window, cx| window.input("what ships", cx));
    frame(cx, &f);
    assert_eq!(app(cx, &f, |a, _, _| a.search_results().len()), 1);
    ui(cx, &f, |window, cx| {
        window.click(("search-row", 1usize), cx)
    });
    frame(cx, &f);
    let (path, cursor, text) = app(cx, &f, |a, _, cx| {
        let ed = a.editor().read(cx);
        (
            a.active_path().map(str::to_string),
            ed.cursor(),
            ed.text().to_string(),
        )
    });
    assert_eq!(path.as_deref(), Some("Projects/Launch plan.md"));
    assert!(
        text[cursor..].starts_with("From the"),
        "{:?}",
        &text[cursor..]
    );
}

#[gpui_kit::test]
fn the_search_button_puts_the_cursor_in_its_field(cx: &mut TestAppContext) {
    let f = fixture(cx);
    ui(cx, &f, |window, cx| window.click("pane-search", cx));
    frame(cx, &f);
    ui(cx, &f, |window, cx| window.input("what ships", cx));
    frame(cx, &f);
    assert_eq!(app(cx, &f, |a, _, _| a.search_results().len()), 1);
}

#[gpui_kit::test]
fn the_sidebar_shortcuts_are_the_swift_apps(cx: &mut TestAppContext) {
    use noteki::app::{LeftPane, RightPane};
    let f = fixture(cx);
    let layout = |cx: &mut TestAppContext| {
        app(cx, &f, |a, _, _| {
            let s = a.settings();
            (
                s.left_sidebar_open,
                s.left_pane,
                s.right_sidebar_open,
                s.right_pane,
            )
        })
    };
    let before = layout(cx);
    press(cx, &f, "cmd-\\");
    assert_eq!(layout(cx).0, !before.0);
    press(cx, &f, "ctrl-cmd-2");
    assert_eq!((layout(cx).0, layout(cx).1), (true, LeftPane::Tags));
    press(cx, &f, "ctrl-cmd-3");
    assert_eq!(layout(cx).1, LeftPane::Search);
    // From the search field too, which ⌃⌘3 gave the keyboard.
    press(cx, &f, "ctrl-cmd-1");
    assert_eq!(layout(cx).1, LeftPane::Files);
    press(cx, &f, "alt-cmd-2");
    assert_eq!((layout(cx).2, layout(cx).3), (true, RightPane::Backlinks));
    press(cx, &f, "alt-cmd-1");
    assert_eq!(layout(cx).3, RightPane::Outline);
    press(cx, &f, "cmd-|");
    assert!(!layout(cx).2);
    press(cx, &f, "cmd-j");
    assert_eq!((layout(cx).2, layout(cx).3), (true, RightPane::Terminal));
    press(cx, &f, "cmd-j");
    assert!(!layout(cx).2);
}

#[gpui_kit::test]
fn every_shortcut_is_one_a_mac_keyboard_can_send(cx: &mut TestAppContext) {
    let _f = fixture(cx);
    // macOS gives ⇧ with a key that is not a letter as the shifted character:
    // ⇧⌘] arrives as ⌘}, never as `cmd-shift-]`.
    let unreachable: Vec<String> = cx.update(|cx| {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        keymap
            .bindings()
            .flat_map(|b| b.keystrokes())
            .filter(|k| {
                let key = k.key();
                k.modifiers().shift
                    && key.chars().count() == 1
                    && !key.chars().all(|c| c.is_ascii_alphabetic())
            })
            .map(|k| format!("{:?}+{}", k.modifiers(), k.key()))
            .collect()
    });
    assert!(unreachable.is_empty(), "{unreachable:?}");
}

// The Mac's keystrokes, read back as the Mac writes them.
#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn the_linux_shortcuts_are_valid_and_never_two_commands(cx: &mut TestAppContext) {
    use std::collections::HashMap;
    let _f = fixture(cx);
    let ours = ["noteki::", "noteki_app::", "note_editor::", "note_find::"];
    let bindings: Vec<(String, String, String)> = cx.update(|cx| {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        keymap
            .bindings()
            .filter(|b| ours.iter().any(|ns| b.action().name().starts_with(ns)))
            .map(|b| {
                let mac = b
                    .keystrokes()
                    .iter()
                    .map(|k| k.unparse(gpui_kit::OperatingSystem::Mac))
                    .collect::<Vec<_>>()
                    .join(" ");
                let context = format!("{:?}", b.predicate());
                (mac, context, b.action().name().to_string())
            })
            .collect()
    });
    assert!(bindings.len() > 100, "{}", bindings.len());
    let mut seen: HashMap<(String, String), String> = HashMap::new();
    for (mac, context, action) in bindings {
        // The Trash in Files is Delete there, given apart.
        if action.ends_with("TrashSelectedAction") {
            continue;
        }
        let Some(linux) = noteki::keys::linux(&mac) else {
            continue;
        };
        assert!(
            gpui_kit::Keystroke::parse_with_os(&linux, gpui_kit::OperatingSystem::Linux).is_ok(),
            "{mac} → {linux}"
        );
        if let Some(other) = seen.insert((linux.clone(), context.clone()), action.clone()) {
            assert_eq!(other, action, "{linux} ({mac}) in {context}");
        }
    }
}

// The Mac's keystrokes, read back as the Mac writes them.
#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn the_menus_show_the_swift_apps_shortcuts(cx: &mut TestAppContext) {
    use noteki::app::{SearchInVaultAction, SwitchSearchPane};
    let _f = fixture(cx);
    // A menu item shows the first binding of its action.
    let first = |cx: &mut TestAppContext, action: &dyn gpui_kit::Action| {
        cx.update(|cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let b = keymap
                .bindings_for_action(action)
                .next()
                .expect("a binding");
            b.keystrokes()
                .iter()
                .map(|k| k.unparse(gpui_kit::OperatingSystem::Mac))
                .collect::<Vec<_>>()
                .join(" ")
        })
    };
    assert_eq!(first(cx, &SwitchSearchPane), "ctrl-cmd-3");
    assert_eq!(first(cx, &SearchInVaultAction), "cmd-shift-f");
}

#[gpui_kit::test]
fn shift_cmd_brackets_change_tab_as_the_mac_sends_them(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::NewTab, w, cx)
    });
    app(cx, &f, |a, w, cx| {
        a.open_path("Reading list.md", OpenIn::NewTab, w, cx)
    });
    let active =
        |cx: &mut TestAppContext| app(cx, &f, |a, _, _| a.active_path().map(str::to_string));
    press(cx, &f, "cmd-{");
    assert_eq!(active(cx).as_deref(), Some("Ideas.md"));
    press(cx, &f, "cmd-}");
    assert_eq!(active(cx).as_deref(), Some("Reading list.md"));
}

#[gpui_kit::test]
fn the_menu_bar_has_settings_under_the_apps_name(cx: &mut TestAppContext) {
    cx.update(noteki::app::set_app_menus);
    let menus = cx.update(|cx| cx.get_menus()).expect("a menu bar");
    let names: Vec<String> = menus.iter().map(|m| m.name.to_string()).collect();
    assert_eq!(names[0], "Noteki");
    let first: Vec<String> = menus[0]
        .items
        .iter()
        .filter_map(|i| match i {
            gpui_kit::OwnedMenuItem::Action { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert!(first.contains(&"Settings…".to_string()), "{first:?}");
    assert!(first.contains(&"Quit Noteki".to_string()), "{first:?}");
    for menu in ["File", "Edit", "Format", "View", "Go", "Window", "Help"] {
        assert!(names.contains(&menu.to_string()), "{names:?}");
    }
}

#[gpui_kit::test]
fn the_caret_is_as_tall_as_the_letters_not_the_whole_row(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "testo\naltro", 2);
    frame(cx, &f);
    let (row, drawn) = app(cx, &f, |a, _, cx| {
        let ed = a.editor().read(cx);
        (
            ed.caret_bounds(2).unwrap(),
            ed.drawn_caret_bounds(2).unwrap(),
        )
    });
    assert!(
        drawn.size.height < row.size.height,
        "shorter than its row: {drawn:?} in {row:?}"
    );
    assert!(
        drawn.top() > row.top() && drawn.bottom() < row.bottom(),
        "centred in it"
    );
}

#[gpui_kit::test]
fn typewriter_mode_keeps_the_line_being_written_in_the_middle(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text: String = (0..300).map(|i| format!("Riga {i}\n")).collect();
    let middle = text.find("Riga 150").unwrap();
    editor_with(cx, &f, &text, middle);
    ui(cx, &f, |w, cx| {
        w.dispatch_action(Box::new(noteki::app::ToggleTypewriterMode), cx)
    });
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, cx| (
            a.settings().typewriter_mode,
            a.editor().read(cx).modes()
        )),
        (true, (false, true)),
        "on, and kept in the settings"
    );
    let centred_off = |cx: &mut TestAppContext| {
        app(cx, &f, |a, _, cx| {
            let ed = a.editor().read(cx);
            let (view, caret) = (ed.viewport(), ed.caret_bounds(ed.cursor()).unwrap());
            f32::from(caret.top() + caret.size.height / 2. - view.top() - view.size.height / 2.)
        })
    };
    for keys in ["down", "down down down", "up", "x"] {
        press(cx, &f, keys);
        frame(cx, &f);
        frame(cx, &f);
        let off = centred_off(cx);
        assert!(
            off.abs() < 2.,
            "after {keys}, the line is {off} px from the middle"
        );
    }
    // The first line can come to the middle too: half a view of room above it.
    press(cx, &f, "cmd-up");
    frame(cx, &f);
    frame(cx, &f);
    let off = centred_off(cx);
    assert!(off.abs() < 2., "the first line is {off} px from the middle");
}

#[gpui_kit::test]
fn focus_mode_is_a_setting_of_every_window_ticked_in_the_view_menu(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "uno\n\ndue", 0);
    ui(cx, &f, |w, cx| {
        w.dispatch_action(Box::new(noteki::app::ToggleFocusMode), cx)
    });
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, cx| a.editor().read(cx).modes()),
        (true, false)
    );
    let view = noteki::app::menus::app_menus(&app(cx, &f, |a, _, _| a.settings().clone()))
        .into_iter()
        .find(|m| m.name == "View")
        .unwrap();
    let ticked = view.items.iter().any(|i| {
        matches!(i, gpui_kit::MenuItem::Action { name, checked: true, .. } if name == "Focus Mode")
    });
    assert!(ticked, "View › Focus Mode ticked");
    ui(cx, &f, |w, cx| {
        w.dispatch_action(Box::new(noteki::app::ToggleFocusMode), cx)
    });
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, cx| a.editor().read(cx).modes()),
        (false, false)
    );
}

#[gpui_kit::test]
fn the_format_bar_chosen_in_settings_formats_the_selection(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "una parola", 4);
    let shown = |cx: &mut TestAppContext| ui(cx, &f, |w, _| w.try_find("format-bar").is_some());
    assert!(!shown(cx), "hidden at first");
    app(cx, &f, |a, w, cx| {
        a.update_settings(|s| s.show_format_bar = true, w, cx)
    });
    frame(cx, &f);
    assert!(shown(cx));
    press(cx, &f, "alt-shift-right");
    ui(cx, &f, |w, cx| w.click("format-bar-bold", cx));
    frame(cx, &f);
    assert_eq!(editor_state(cx, &f).0, "una **parola**");
    ui(cx, &f, |w, cx| w.click("format-bar-task", cx));
    frame(cx, &f);
    assert_eq!(editor_state(cx, &f).0, "- [ ] una **parola**");
}

#[gpui_kit::test]
fn the_interface_size_scales_the_interface_not_the_text(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "testo", 0);
    let measure = |cx: &mut TestAppContext| {
        frame(cx, &f);
        let rem = ui(cx, &f, |w, _| f32::from(w.rem_size()));
        let text = app(cx, &f, |a, _, cx| {
            f32::from(a.editor().read(cx).caret_bounds(0).unwrap().size.height)
        });
        (rem, text)
    };
    let (medium, text) = measure(cx);
    assert_eq!(medium, 16.);
    app(cx, &f, |a, w, cx| {
        a.update_settings(
            |s| s.interface_size = noteki::app::settings::InterfaceSize::Large,
            w,
            cx,
        )
    });
    let (large, same_text) = measure(cx);
    assert!(large > medium, "the interface grows: {large}");
    assert_eq!(same_text, text, "the Note's text keeps its size");
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn misspelled_words_of_the_prose_are_marked_not_the_one_being_typed(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let text = "This sentense is fine\n\n`sentense` in code\n\nAnd then";
    editor_with(cx, &f, text, text.len());
    let marked = |cx: &mut TestAppContext| {
        app(cx, &f, |a, _, cx| {
            a.editor().update(cx, |e, _| (*e.misspelled()).clone())
        })
    };
    assert_eq!(marked(cx), vec![5..13], "the prose's word, not the code's");
    // The word the cursor is in is being typed: left alone until it moves on.
    type_in_editor(cx, &f, " wrod");
    assert_eq!(marked(cx), vec![5..13]);
    app(cx, &f, |a, w, cx| {
        a.update_settings(|s| s.check_spelling = false, w, cx)
    });
    assert!(marked(cx).is_empty(), "turned off in Settings");
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn a_right_click_on_a_misspelled_word_offers_its_guesses(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt;
    use gpui_kit::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
    let f = fixture(cx);
    let text = "This sentense is fine\n\nAnd then";
    editor_with(cx, &f, text, text.len());
    let (x, y) = caret_at(cx, &f, 8);
    let at = gpui_kit::point(gpui_kit::px(x + 1.), gpui_kit::px(y + 6.));
    ui(cx, &f, |window, cx| {
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Right,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Right,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
            cx,
        );
    });
    frame(cx, &f);
    // The cursor went into the word: it stays marked, it was not typed.
    let marked = app(cx, &f, |a, _, cx| {
        a.editor().update(cx, |e, _| (*e.misspelled()).clone())
    });
    assert_eq!(marked, vec![5..13]);
    let guess = ui(cx, &f, |w, _| {
        w.try_find_by_label("sentence").map(|e| e.bounds().center())
    });
    let guess = guess.expect("the guess in the menu");
    click(cx, &f, (f32::from(guess.x), f32::from(guess.y)), 1);
    frame(cx, &f);
    assert_eq!(editor_state(cx, &f).0, "This sentence is fine\n\nAnd then");
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn a_misspelled_word_is_corrected_as_it_ends_and_undo_puts_it_back(cx: &mut TestAppContext) {
    let f = fixture(cx);
    editor_with(cx, &f, "I will ", 7);
    type_in_editor(cx, &f, "recieve");
    type_in_editor(cx, &f, " ");
    assert_eq!(editor_state(cx, &f).0, "I will receive ");
    press(cx, &f, "cmd-z");
    assert_eq!(editor_state(cx, &f).0, "I will recieve ");
    app(cx, &f, |a, w, cx| {
        a.update_settings(|s| s.correct_spelling = false, w, cx)
    });
    type_in_editor(cx, &f, "agian ");
    assert!(editor_state(cx, &f).0.ends_with("agian "), "turned off");
}

/// ADR 0005: Takku writes, you type, and autosave runs before Noteki has
/// handled the file event (FS_SETTLE). The save reads the file first and
/// merges, instead of writing over Takku's Summary (found by a statechart).
#[gpui_kit::test]
fn autosave_before_the_file_event_merges_takku_s_summary(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    let before = read(&f, "Ideas.md");
    let takku = format!("{before}\n## Summary\nBy Takku\n");
    std::fs::write(f.vault.join("Ideas.md"), &takku).unwrap(); // no event handled yet
    type_in_editor(cx, &f, "Mie note ");
    wait_autosave(cx);
    let disk = read(&f, "Ideas.md");
    assert!(
        disk.starts_with("Mie note ") && disk.contains("By Takku"),
        "{disk}"
    );
    let shown = app(cx, &f, |a, _, cx| a.editor_text(cx));
    assert_eq!(shown, disk, "the editor shows the merge at once");
    // The event that comes later changes nothing.
    let abs = f.vault.join("Ideas.md");
    app(cx, &f, |a, w, cx| {
        a.handle_fs_changes(std::slice::from_ref(&abs), w, cx)
    });
    assert_eq!(read(&f, "Ideas.md"), disk);
}

/// The same, when Takku and you changed the same line: nothing is written,
/// and the Conflict is shown.
#[gpui_kit::test]
fn autosave_before_the_file_event_never_writes_over_a_conflict(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    let before = read(&f, "Ideas.md");
    let theirs = format!("Takku {before}");
    std::fs::write(f.vault.join("Ideas.md"), &theirs).unwrap();
    type_in_editor(cx, &f, "Mie note ");
    wait_autosave(cx);
    assert_eq!(
        read(&f, "Ideas.md"),
        theirs,
        "the file is left as Takku wrote it"
    );
    assert!(status(cx, &f).contains("choose a version"));
}

/// Takku writes above the line you are typing on (its Summary goes above
/// Personal notes): after the Merge the cursor is still where you were typing,
/// not at the same offset, inside Takku's text.
#[gpui_kit::test]
fn the_cursor_stays_where_you_type_when_takku_writes_above_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let note = "Physics/Euler's identity.md";
    app(cx, &f, |a, w, cx| {
        a.open_path(note, OpenIn::CurrentTab, w, cx)
    });
    type_in_editor(cx, &f, "Mie note ");
    let before = read(&f, note);
    let takku = before.replacen("tags: [math]\n", "tags: [math]\nstatus: done\n", 1);
    assert_ne!(takku, before);
    // Heard as an event (FS_SETTLE passed)…
    external_write(cx, &f, note, Some(&takku));
    let (text, cursor) = app(cx, &f, |a, _, cx| {
        (a.editor_text(cx), a.editor().read(cx).cursor())
    });
    assert!(text.contains("status: done"), "{text}");
    assert_eq!(
        &text[..cursor],
        &text[..text.find("Mie note ").unwrap() + 9]
    );
    // …and found by the save itself, before the event.
    type_in_editor(cx, &f, "ancora ");
    let disk = read(&f, note);
    std::fs::write(
        f.vault.join(note),
        disk.replacen("status: done\n", "status: done\nby: Takku\n", 1),
    )
    .unwrap();
    wait_autosave(cx);
    let (text, cursor) = app(cx, &f, |a, _, cx| {
        (a.editor_text(cx), a.editor().read(cx).cursor())
    });
    assert!(text.contains("by: Takku"), "{text}");
    assert!(
        text[..cursor].ends_with("Mie note ancora "),
        "cursor at {cursor} in {text:?}"
    );
}

/// The Tab you leave is saved: if Takku wrote its Note meanwhile, unheard
/// of yet, the save merges it, and the Note you go to is left untouched.
#[gpui_kit::test]
fn a_tab_left_behind_merges_takku_s_write_when_saved(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx);
        a.open_path("Physics/Euler's identity.md", OpenIn::NewTab, w, cx);
        a.activate_tab(0, w, cx);
    });
    cx.run_until_parked();
    let euler_before = read(&f, "Physics/Euler's identity.md");
    type_in_editor(cx, &f, "Mie note ");
    let before = read(&f, "Ideas.md");
    std::fs::write(
        f.vault.join("Ideas.md"),
        format!("{before}\n## Summary\nBy Takku\n"),
    )
    .unwrap();
    app(cx, &f, |a, w, cx| a.activate_tab(1, w, cx)); // saves the Tab it leaves
    cx.run_until_parked();
    let disk = read(&f, "Ideas.md");
    assert!(
        disk.starts_with("Mie note ") && disk.contains("By Takku"),
        "{disk}"
    );
    let euler_shown = app(cx, &f, |a, _, cx| a.editor_text(cx));
    assert_eq!(
        euler_shown, euler_before,
        "the other Note is shown untouched"
    );
    assert_eq!(read(&f, "Physics/Euler's identity.md"), euler_before);
    app(cx, &f, |a, w, cx| a.activate_tab(0, w, cx));
    cx.run_until_parked();
    assert_eq!(app(cx, &f, |a, _, cx| a.editor_text(cx)), disk);
    wait_autosave(cx);
    assert_eq!(read(&f, "Ideas.md"), disk);
}

/// A folder renamed in one window while Takku had just written a Note open,
/// with unsaved text, in the other: the other window merges, then follows.
#[gpui_kit::test]
fn a_rename_in_one_window_merges_takku_s_write_in_the_other(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, _, cx| a.open_another_window(cx));
    cx.run_until_parked();
    let (w2, b) = other_apps(cx, &[f.window])[0].clone();
    cx.update_window(w2, |_, w, cx| {
        b.update(cx, |b, cx| {
            b.open_path("Physics/Euler's identity.md", OpenIn::CurrentTab, w, cx);
            b.editor().clone().update(cx, |ed, cx| ed.focus(w, cx))
        })
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(w2, |_, window, cx| {
        window.render_frame(cx);
        window.input("Da B ", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let before = read(&f, "Physics/Euler's identity.md");
    std::fs::write(
        f.vault.join("Physics/Euler's identity.md"),
        format!("{before}\n## Summary\nBy Takku\n"),
    )
    .unwrap();
    app(cx, &f, |a, w, cx| a.rename("Physics", "Science", w, cx)).unwrap();
    cx.run_until_parked();
    let disk = read(&f, "Science/Euler's identity.md");
    assert!(
        disk.contains("Da B ") && disk.contains("By Takku"),
        "{disk}"
    );
    let shown = cx
        .update_window(w2, |_, _, cx| b.read(cx).editor_text(cx))
        .unwrap();
    assert_eq!(shown, disk, "B shows the merge under the new name");
}

/// In a Note longer than the window, Takku's Summary comes above the line
/// you are typing on: that line stays where it is on screen, the Summary
/// goes above it, out of view.
#[gpui_kit::test]
fn the_line_you_type_on_stays_on_screen_when_takku_writes_above_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let mut text = String::from("# Meeting\n\n");
    for i in 0..80 {
        text.push_str(&format!("Riga {i}\n"));
    }
    text.push_str("\n## Personal notes\nMie note");
    external_write(cx, &f, "Long.md", Some(&text));
    app(cx, &f, |a, w, cx| {
        a.open_path("Long.md", OpenIn::CurrentTab, w, cx)
    });
    cx.run_until_parked();
    app(cx, &f, |a, _, cx| {
        a.editor().clone().update(cx, |ed, cx| {
            let end = ed.text().len();
            ed.set_selected_range(end..end, cx);
            ed.reveal_cursor(cx);
        })
    });
    frame(cx, &f);
    frame(cx, &f);
    let caret_y = |cx: &mut TestAppContext| {
        app(cx, &f, |a, _, cx| {
            let ed = a.editor().read(cx);
            (ed.caret_bounds(ed.cursor()).unwrap().top(), ed.viewport())
        })
    };
    let (before, view) = caret_y(cx);
    assert!(before >= view.top() && before < view.bottom());
    let mut summary = String::from("## Summary\n");
    for i in 0..40 {
        summary.push_str(&format!("Takku {i}\n"));
    }
    let takku = text.replacen(
        "## Personal notes",
        &format!("{summary}\n## Personal notes"),
        1,
    );
    external_write(cx, &f, "Long.md", Some(&takku));
    frame(cx, &f);
    frame(cx, &f);
    let (after, _) = caret_y(cx);
    assert!(
        (after - before).abs() < px(1.),
        "the caret moved on screen: {before:?} → {after:?}"
    );
    let line = app(cx, &f, |a, _, cx| {
        let ed = a.editor().read(cx);
        ed.text()[..ed.cursor()]
            .lines()
            .last()
            .unwrap_or_default()
            .to_string()
    });
    assert_eq!(line, "Mie note");
}

/// Closes `w` as the user does (the red button): its should-close handler,
/// then the window goes.
fn close_window_as_user(cx: &mut TestAppContext, w: AnyWindowHandle) {
    let closes = gpui_kit::VisualTestContext::from_window(w, cx).simulate_close();
    assert!(closes, "the window refused to close");
    cx.update_window(w, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

/// Closing a window within a second of typing in it: the text is saved at
/// once (the window's autosave goes with it), and the window is freed, its
/// Notes and editor too (the file tree held it, gpui-base keeping the row
/// closure in its state).
#[gpui_kit::test]
fn closing_a_window_saves_its_text_and_frees_it(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, _, cx| a.open_another_window(cx));
    cx.run_until_parked();
    let (w2, b) = other_apps(cx, &[f.window])[0].clone();
    cx.update_window(w2, |_, w, cx| {
        b.update(cx, |b, cx| {
            b.open_path("Ideas.md", OpenIn::CurrentTab, w, cx);
            b.editor().clone().update(cx, |ed, cx| ed.focus(w, cx))
        })
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(w2, |_, window, cx| {
        window.render_frame(cx);
        window.input("Scritto e chiuso ", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let (weak, editor) = cx.update(|cx| (b.downgrade(), b.read(cx).editor().downgrade()));
    drop(b);
    close_window_as_user(cx, w2);
    assert!(
        read(&f, "Ideas.md").contains("Scritto e chiuso"),
        "saved when the window closed, not a second later"
    );
    assert!(weak.upgrade().is_none(), "the closed window is freed");
    assert!(editor.upgrade().is_none(), "its editor too");
}

/// A Note Takku (or the Finder) hands over reaches a window that is open:
/// the second one when the first was closed, a new one when none is left.
#[gpui_kit::test]
fn a_handed_over_note_reaches_an_open_window(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, _, cx| a.open_another_window(cx));
    cx.run_until_parked();
    let (w2, b) = other_apps(cx, &[f.window])[0].clone();
    close_window_as_user(cx, f.window);
    let config = AppConfig {
        settings_path: Some(f.dir.join("settings.json")),
        vault: None,
        watch: false,
        trash_dir: Some(f.dir.join("Trash")),
        slot: 0,
    };
    let note = f.vault.join("Ideas.md");
    cx.update(|cx| noteki::app::hand_over(std::slice::from_ref(&note), &config, cx));
    cx.run_until_parked();
    let shown = cx.update(|cx| b.read(cx).active_path().map(str::to_string));
    assert_eq!(
        shown.as_deref(),
        Some("Ideas.md"),
        "the second window shows it"
    );

    drop(b);
    close_window_as_user(cx, w2);
    assert!(cx.update(|cx| cx.windows().is_empty()));
    cx.update(|cx| noteki::app::hand_over(std::slice::from_ref(&note), &config, cx));
    cx.run_until_parked();
    let opened = other_apps(cx, &[]);
    assert_eq!(opened.len(), 1, "a new window opens");
    let shown = cx.update(|cx| opened[0].1.read(cx).active_path().map(str::to_string));
    assert_eq!(shown.as_deref(), Some("Ideas.md"));
}

/// A Markdown file outside the Vault handed over while the Vault's window is
/// open comes forward in its own window: the Vault's window is not brought
/// forward over it (on the Mac the activation lands after the new window,
/// and the bigger Vault's window covered the Loose file's).
#[gpui_kit::test]
fn a_handed_over_loose_file_comes_forward_alone(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let config = AppConfig {
        settings_path: Some(f.dir.join("settings.json")),
        vault: None,
        watch: false,
        trash_dir: Some(f.dir.join("Trash")),
        slot: 0,
    };
    let loose = f.dir.join("Fuori.md");
    std::fs::write(&loose, "fuori").unwrap();
    cx.update(|cx| noteki::app::hand_over(std::slice::from_ref(&loose), &config, cx));
    cx.run_until_parked();
    let windows = cx.update(|cx| cx.windows());
    assert_eq!(windows.len(), 2, "a window of its own");
    let loose_window = *windows.iter().find(|w| **w != f.window).unwrap();
    assert_eq!(
        cx.update(|cx| cx.active_window()),
        Some(loose_window),
        "the Loose file's window in front, not the Vault's"
    );

    // A Note of the Vault still brings the Vault's window forward.
    let note = f.vault.join("Ideas.md");
    cx.update(|cx| noteki::app::hand_over(std::slice::from_ref(&note), &config, cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.active_window()), Some(f.window));
}

/// A Note the `noteki` command has just made in the Vault opens in a Tab,
/// before the watcher has told Noteki about it.
#[gpui_kit::test]
fn a_note_just_made_in_the_vault_opens(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let made = f.vault.join("Daily").join("Appena fatta.md");
    std::fs::write(&made, "").unwrap();
    app(cx, &f, |a, w, cx| a.open_external(&made, w, cx));
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)).as_deref(),
        Some("Daily/Appena fatta.md")
    );
    // In an Excluded folder it is still not listed: the window only comes forward.
    let hidden = f.vault.join(".hidden");
    std::fs::create_dir_all(&hidden).unwrap();
    let excluded = hidden.join("Nascosta.md");
    std::fs::write(&excluded, "").unwrap();
    app(cx, &f, |a, w, cx| a.open_external(&excluded, w, cx));
    frame(cx, &f);
    assert_eq!(
        app(cx, &f, |a, _, _| a.active_path().map(str::to_string)).as_deref(),
        Some("Daily/Appena fatta.md")
    );
}

/// With no window of the Vault open (Noteki launched for the file, or every
/// window closed), a Markdown file outside the Vault opens alone, without the
/// Vault; ⌘N there brings the Vault's window. A Note of the Vault opens it.
#[gpui_kit::test]
fn a_loose_file_opens_without_the_vault(cx: &mut TestAppContext) {
    let f = fixture(cx);
    let config = AppConfig {
        settings_path: Some(f.dir.join("settings.json")),
        vault: Some(f.vault.clone()),
        watch: false,
        trash_dir: Some(f.dir.join("Trash")),
        slot: 0,
    };
    cx.update(|cx| noteki::app::register_vault_commands(config.clone(), cx));
    close_window_as_user(cx, f.window);
    assert!(cx.update(|cx| cx.windows().is_empty()));

    let loose = f.dir.join("Fuori.md");
    std::fs::write(&loose, "fuori").unwrap();
    cx.update(|cx| noteki::app::hand_over(std::slice::from_ref(&loose), &config, cx));
    cx.run_until_parked();
    let windows = cx.update(|cx| cx.windows());
    assert_eq!(windows.len(), 1, "the Loose file's window alone");
    assert!(other_apps(cx, &[]).is_empty(), "no window of the Vault");
    let loose_window = windows[0];
    assert_eq!(cx.update(|cx| cx.active_window()), Some(loose_window));
    cx.update_window(loose_window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.update_window(loose_window, |_, window, cx| window.input("Ecco ", cx))
        .unwrap();
    wait_autosave(cx);
    assert_eq!(std::fs::read_to_string(&loose).unwrap(), "Ecco fuori");

    // ⌘N in the Loose file's window: the Vault's window opens, in front.
    cx.update_window(loose_window, |_, window, cx| {
        window.dispatch_action(Box::new(noteki::app::NewNoteAction), cx)
    })
    .unwrap();
    cx.run_until_parked();
    let vault = other_apps(cx, &[]);
    assert_eq!(vault.len(), 1, "the Vault's window opens");
    assert_eq!(cx.update(|cx| cx.active_window()), Some(vault[0].0));
    // Again from the Loose file: the same window comes back, no other.
    cx.update_window(loose_window, |_, window, cx| {
        window.dispatch_action(Box::new(noteki::app::NewWindowAction), cx)
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(other_apps(cx, &[]).len(), 1);
    let (w, b) = vault[0].clone();
    drop(vault);
    drop(b);
    close_window_as_user(cx, w);

    // A Note of the Vault, with only the Loose file open: the Vault opens.
    let note = f.vault.join("Ideas.md");
    cx.update(|cx| noteki::app::hand_over(std::slice::from_ref(&note), &config, cx));
    cx.run_until_parked();
    let vault = other_apps(cx, &[]);
    assert_eq!(vault.len(), 1);
    let shown = cx.update(|cx| vault[0].1.read(cx).active_path().map(str::to_string));
    assert_eq!(shown.as_deref(), Some("Ideas.md"));
}

/// The Dock icon clicked with every window closed opens one, with the
/// Vault and its Tabs as they were left; with a window open, none more.
#[gpui_kit::test]
fn the_dock_icon_opens_a_window_when_none_is_left(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    let config = AppConfig {
        settings_path: Some(f.dir.join("settings.json")),
        vault: None,
        watch: false,
        trash_dir: Some(f.dir.join("Trash")),
        slot: 0,
    };
    cx.update(|cx| noteki::app::reopen(&config, cx));
    cx.run_until_parked();
    assert_eq!(
        other_apps(cx, &[]).len(),
        1,
        "no second window while one is open"
    );

    close_window_as_user(cx, f.window);
    assert!(cx.update(|cx| cx.windows().is_empty()));
    cx.update(|cx| noteki::app::reopen(&config, cx));
    cx.run_until_parked();
    let opened = other_apps(cx, &[]);
    assert_eq!(opened.len(), 1, "a window opens");
    let shown = cx.update(|cx| opened[0].1.read(cx).active_path().map(str::to_string));
    assert_eq!(
        shown.as_deref(),
        Some("Ideas.md"),
        "the Vault as it was left"
    );
}

#[gpui_kit::test]
fn right_sidebar_terminal_opens_lazily_and_switches_back(cx: &mut TestAppContext) {
    let f = fixture(cx);
    app(cx, &f, |a, w, cx| {
        a.open_path("Ideas.md", OpenIn::CurrentTab, w, cx)
    });
    // Terminal is not rendered while on Outline.
    assert!(ui(cx, &f, |w, _| w.try_find("terminal-view").is_none()));

    // Clicking the Terminal tab spawns and shows the embedded terminal + actions.
    ui(cx, &f, |w, cx| w.click("pane-terminal", cx));
    frame(cx, &f);
    assert!(ui(cx, &f, |w, _| w.find("terminal-view").visible()));
    assert!(ui(cx, &f, |w, _| w.find("terminal-restart").visible()));
    assert!(ui(cx, &f, |w, _| w.find("terminal-insert-path").visible()));

    // Switching back to Outline hides the terminal view.
    ui(cx, &f, |w, cx| w.click("pane-outline", cx));
    frame(cx, &f);
    assert!(ui(cx, &f, |w, _| w.try_find("terminal-view").is_none()));
}
