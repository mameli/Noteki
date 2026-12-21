//! A Loose file: a Markdown file outside the Vault, opened from the Finder,
//! in a window of its own with one Tab and no sidebars (SPEC › Takku). It is
//! saved like a Note (atomically, a second after the last change) and merged
//! with what another app wrote when the window comes back to the front.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::component::TitleBar;
use gpui_kit::{
    div, px, size, AnyWindowHandle, AppContext as _, Bounds, Context, Entity, Global,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Task, Window, WindowBounds, WindowOptions,
};

use super::{
    CloseTabAction, ExportHtmlAction, ExportPdfAction, FormatBoldAction, FormatBulletAction,
    FormatCodeAction, FormatItalicAction, FormatNumberedAction, FormatQuoteAction,
    FormatStrikeAction, PrintAction, Settings, ZoomIn, ZoomOut, ZoomReset, AUTOSAVE_DELAY,
};
use crate::core::document::{ExternalOutcome, NoteDoc};
use crate::core::editor::format::{LineFormat, Wrap};
use crate::core::markdown::Link;
use crate::core::vault::write_note_atomic;
use crate::core::wikilink::VaultIndex;
use crate::editor::{Format, NoteEditor, NoteEditorEvent};
use crate::theme::NotekiPalette;

#[derive(Default)]
struct OpenLooseFiles(HashMap<PathBuf, AnyWindowHandle>);
impl Global for OpenLooseFiles {}

pub struct LooseFile {
    path: PathBuf,
    /// The Format bar, as Settings had it when the window opened.
    format_bar: bool,
    font_size: f32,
    doc: NoteDoc,
    editor: Entity<NoteEditor>,
    autosave: Option<Task<()>>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl LooseFile {
    /// Opens `path` in a new window; an error when it cannot be read. With no
    /// `palette` (no window of the Vault open, which sets the theme), the
    /// window sets the theme of `settings` itself.
    pub fn open(
        path: PathBuf,
        palette: Option<NotekiPalette>,
        settings: &Settings,
        cx: &mut gpui_kit::App,
    ) -> Result<(), String> {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        // Bring the existing window forward instead of opening a duplicate.
        if let Some(existing) = cx
            .try_global::<OpenLooseFiles>()
            .and_then(|g| g.0.get(&path).copied())
        {
            if cx.windows().contains(&existing) {
                let _ = existing.update(cx, |_, window, _| super::reveal_window(window));
                return Ok(());
            }
        }
        let settings = settings.clone();
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
        let bounds = Bounds::centered(None, size(px(820.), px(760.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitleBar::title_bar_options()),
            app_id: Some(super::APP_ID.into()),
            window_min_size: Some(size(px(420.), px(300.))),
            ..Default::default()
        };
        let open_path = path.clone();
        let task = gpui_kit::open_window(options, cx, move |window, cx| {
            let palette = palette.unwrap_or_else(|| {
                let p = crate::theme::apply_noteki_theme(
                    settings.theme_name,
                    settings.appearance,
                    window,
                    cx,
                );
                crate::theme::set_interface_size(settings.interface_size.rem(), cx);
                p
            });
            cx.new(|cx| Self::new(path, text, palette, &settings, window, cx))
        });
        cx.spawn(async move |cx| {
            let Ok((handle, _)) = task.await else { return };
            let _ = cx.update(|cx| {
                cx.default_global::<OpenLooseFiles>()
                    .0
                    .insert(open_path, handle);
                let _ = handle.update(cx, |_, window, _| super::reveal_window(window));
                cx.activate(true);
            });
        })
        .detach();
        Ok(())
    }

    fn new(
        path: PathBuf,
        text: String,
        palette: NotekiPalette,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let key = path.to_string_lossy().to_string();
        let editor = cx.new(|cx| {
            let mut ed = NoteEditor::new(palette, window, cx);
            ed.set_font_size(px(settings.font_size), cx);
            ed.set_text_settings(
                &settings.font_family,
                &settings.code_font,
                settings.line_limit(),
                cx,
            );
            ed.open_note(&key, &text, 0, cx);
            ed.set_spelling(settings.check_spelling, settings.correct_spelling, cx);
            ed
        });
        editor.update(cx, |ed, cx| ed.focus(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(
                &editor,
                window,
                |this, _, ev: &NoteEditorEvent, window, cx| match ev {
                    NoteEditorEvent::Changed => {
                        let text = this.editor.read(cx).text().to_string();
                        if this.doc.edit(&text) {
                            this.schedule_save(window, cx);
                        }
                    }
                    NoteEditorEvent::OpenLink { link: Link::Url(url), .. } => {
                        cx.open_url(url);
                    }
                    _ => {}
                },
            ),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.merge_from_disk(cx);
                } else {
                    this.save(cx);
                }
            }),
            cx.on_release(|this, cx| {
                let _ = this.save_reconciled(None);
                if let Some(g) = cx.try_global::<OpenLooseFiles>() {
                    if g.0.contains_key(&this.path) {
                        let path = this.path.clone();
                        cx.default_global::<OpenLooseFiles>().0.remove(&path);
                    }
                }
            }),
        ];
        Self {
            path,
            format_bar: settings.show_format_bar,
            font_size: settings.font_size,
            doc: NoteDoc::new(text),
            editor,
            autosave: None,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn schedule_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.autosave = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| this.save(cx));
        }));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.error = self.save_reconciled(Some(cx)).err();
        cx.notify();
    }

    fn save_reconciled(&mut self, cx: Option<&mut Context<Self>>) -> Result<(), String> {
        if !self.doc.should_save() {
            return Ok(());
        }
        // Reconcile external changes before writing, just like NotekiApp::save_note.
        match std::fs::read_to_string(&self.path) {
            Ok(disk) if disk != self.doc.base() => {
                let outcome = self.doc.on_disk_changed(Some(&disk));
                if matches!(outcome, ExternalOutcome::Reloaded | ExternalOutcome::Merged) {
                    if let Some(cx) = cx {
                        let text = self.doc.text().to_string();
                        self.editor.update(cx, |ed, cx| ed.follow_text(&text, cx));
                    }
                }
                if outcome == ExternalOutcome::Conflict {
                    return Err("Changed on disk and here: your text is kept".into());
                }
                if !self.doc.should_save() {
                    return Ok(());
                }
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !self.doc.force_write() {
                    self.doc.on_disk_changed(None);
                    return Err("Deleted by another app: your text is kept".into());
                }
            }
            Err(e) => return Err(format!("Cannot read file before saving: {e}")),
        }
        let (Some(dir), Some(name)) = (self.path.parent(), self.path.file_name()) else {
            return Err("Invalid path".into());
        };
        let text = self.doc.text().to_string();
        write_note_atomic(dir, &name.to_string_lossy(), &text)?;
        self.doc.mark_saved(&text);
        Ok(())
    }

    fn format(&mut self, f: Format, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |ed, cx| {
            ed.format(f, cx);
            ed.focus(window, cx);
        });
    }

    fn zoom(&mut self, delta: Option<f32>, cx: &mut Context<Self>) {
        let next = match delta {
            Some(d) => (self.font_size + d).clamp(
                super::settings::MIN_FONT_SIZE,
                super::settings::MAX_FONT_SIZE,
            ),
            None => super::settings::Settings::default().font_size,
        };
        self.font_size = next;
        self.editor.update(cx, |ed, cx| ed.set_font_size(px(next), cx));
        cx.notify();
    }

    fn export_page(&self) -> (String, String, PathBuf) {
        let title = self
            .path
            .file_stem()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Note".into());
        let dir = self.path.parent().map(PathBuf::from).unwrap_or_default();
        let canon_dir = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        let index = VaultIndex::from_tree(&[]);
        let html = crate::core::export::note_html(self.doc.text(), &title, None, &index, |src| {
            let mime = crate::core::export::image_mime(src)?;
            let file = std::fs::canonicalize(dir.join(src)).ok()?;
            if !file.starts_with(&canon_dir) || !file.is_file() {
                return None;
            }
            Some((std::fs::read(file).ok()?, mime))
        });
        (html, title, dir)
    }

    fn export_html(&mut self, cx: &mut Context<Self>) {
        let (html, title, dir) = self.export_page();
        let dir = dirs::download_dir().unwrap_or(dir);
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("{title}.html")));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(target))) = rx.await else {
                return;
            };
            let result = std::fs::write(&target, html);
            let _ = this.update(cx, |me, cx| {
                me.error = result.err().map(|e| format!("Could not export: {e}"));
                cx.notify();
            });
        })
        .detach();
    }

    fn export_pdf(&mut self, cx: &mut Context<Self>) {
        let (html, title, dir) = self.export_page();
        let dir = dirs::download_dir().unwrap_or(dir);
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("{title}.pdf")));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(target))) = rx.await else {
                return;
            };
            let (tx, done) = async_channel::bounded::<Result<(), String>>(1);
            super::print::run(&html, &title, super::print::Job::Pdf(target), move |r| {
                let _ = tx.try_send(r);
            });
            let Ok(result) = done.recv().await else {
                return;
            };
            let _ = this.update(cx, |me, cx| {
                me.error = result.err().map(|e| format!("Could not export: {e}"));
                cx.notify();
            });
        })
        .detach();
    }

    fn print_note(&mut self, cx: &mut Context<Self>) {
        let (html, title, _) = self.export_page();
        let (tx, done) = async_channel::bounded::<Result<(), String>>(1);
        super::print::run(&html, &title, super::print::Job::Print, move |r| {
            let _ = tx.try_send(r);
        });
        cx.spawn(async move |this, cx| {
            let Ok(result) = done.recv().await else {
                return;
            };
            let _ = this.update(cx, |me, cx| {
                me.error = result.err().map(|e| format!("Could not print: {e}"));
                cx.notify();
            });
        })
        .detach();
    }

    /// What another app wrote meanwhile, merged as for a Note.
    fn merge_from_disk(&mut self, cx: &mut Context<Self>) {
        let disk = std::fs::read_to_string(&self.path).ok();
        match self.doc.on_disk_changed(disk.as_deref()) {
            outcome @ (ExternalOutcome::Reloaded | ExternalOutcome::Merged) => {
                let text = self.doc.text().to_string();
                self.editor.update(cx, |ed, cx| ed.follow_text(&text, cx));
                if outcome == ExternalOutcome::Merged {
                    self.save(cx);
                }
            }
            ExternalOutcome::Conflict => {
                self.error = Some("Changed on disk and here: your text is kept".into())
            }
            ExternalOutcome::Deleted => {
                self.error = Some("Deleted by another app: your text is kept".into())
            }
            ExternalOutcome::Unchanged | ExternalOutcome::Synced => {}
        }
        cx.notify();
    }
}

impl Render for LooseFile {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_kit::component::ActiveTheme as _;
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let title = match &self.error {
            Some(e) => format!("{name} — {e}"),
            None => name,
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .on_action(cx.listener(|this, _: &CloseTabAction, window, cx| {
                this.save(cx);
                window.remove_window();
            }))
            .on_action(cx.listener(|this, _: &FormatBoldAction, w, cx| {
                this.format(Format::Wrap(Wrap::Bold), w, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatItalicAction, w, cx| {
                this.format(Format::Wrap(Wrap::Italic), w, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatStrikeAction, w, cx| {
                this.format(Format::Wrap(Wrap::Strikethrough), w, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatCodeAction, w, cx| {
                this.format(Format::Wrap(Wrap::Code), w, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatQuoteAction, w, cx| {
                this.format(Format::Lines(LineFormat::Quote), w, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatBulletAction, w, cx| {
                this.format(Format::Lines(LineFormat::Bullet), w, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatNumberedAction, w, cx| {
                this.format(Format::Lines(LineFormat::Numbered), w, cx)
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(Some(1.), cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(Some(-1.), cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.zoom(None, cx)))
            .on_action(cx.listener(|this, _: &ExportHtmlAction, _, cx| this.export_html(cx)))
            .on_action(cx.listener(|this, _: &ExportPdfAction, _, cx| this.export_pdf(cx)))
            .on_action(cx.listener(|this, _: &PrintAction, _, cx| this.print_note(cx)))
            .child(TitleBar::new().child(div().text_sm().child(title)))
            .children(self.format_bar.then(|| {
                let editor = self.editor.clone();
                super::format_bar::format_bar(
                    std::rc::Rc::new(move |f, w, cx| {
                        editor.update(cx, |ed, cx| {
                            ed.format(f, cx);
                            ed.focus(w, cx);
                        })
                    }),
                    None,
                    cx,
                )
            }))
            .child(div().flex_1().min_h_0().child(self.editor.clone()))
    }
}
