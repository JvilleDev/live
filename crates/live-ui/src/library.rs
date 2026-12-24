//! Scene collections and profiles, like OBS's menus of the same names. The dialog shows the one in
//! use of each and what can be done with it; importing from OBS is a view of its own.

use crate::components::{Help as _, LINE, MUTED, PANEL, RAISED, chip, error_text, heading, icon_button, muted_text, note, primary_button};
use crate::modal::{self, Frame, Modal, Motion};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FontWeight, Global, IntoElement, PathPromptOptions, Render, SharedString, Stateful, Subscription, Window, div, prelude::*, px, rgb, rgba,
};
use live_engine::{Engine, ImportReport, ObsEntry, ObsLibrary, StreamState, Studio, discover_obs};
use std::{path::Path, sync::Arc};

/// Bumped by whoever wants the dialog open.
#[derive(Default)]
struct LibraryRequest(u64);
impl Global for LibraryRequest {}

pub fn request(cx: &mut App) {
    let next = cx.try_global::<LibraryRequest>().map_or(0, |r| r.0) + 1;
    cx.set_global(LibraryRequest(next));
}

const LOCKED: &str = "Stop streaming and recording first";

#[derive(Clone, Copy, PartialEq)]
enum Shelf {
    Collections,
    Profiles,
}

impl Shelf {
    fn noun(self) -> &'static str {
        match self {
            Self::Collections => "collection",
            Self::Profiles => "profile",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Collections => "col",
            Self::Profiles => "pro",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Naming {
    New,
    Duplicate,
    Rename,
}

/// The name being typed for a new, copied or renamed entry.
struct Editor {
    shelf: Shelf,
    naming: Naming,
    input: Entity<InputState>,
    _enter: Subscription,
}

pub struct LibraryDialog {
    engine: Arc<Engine>,
    motion: Motion,
    obs: ObsLibrary,
    importing: bool,
    editor: Option<Editor>,
    /// The entry whose deletion waits to be confirmed.
    deleting: Option<(Shelf, String)>,
    report: Option<ImportReport>,
    error: Option<String>,
    _watch: Subscription,
}

impl LibraryDialog {
    pub fn new(engine: Arc<Engine>, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe_global::<LibraryRequest>(|this, cx| {
            this.motion.show();
            this.obs = discover_obs();
            this.importing = false;
            (this.editor, this.deleting, this.report, this.error) = (None, None, None, None);
            cx.notify();
        });
        Self { engine, motion: Motion::default(), obs: ObsLibrary::default(), importing: false, editor: None, deleting: None, report: None, error: None, _watch: watch }
    }

    /// Profiles set where and how the stream goes out, so they are locked while it does.
    fn outputting(&self) -> bool {
        let snap = self.engine.snapshot();
        snap.recording.is_some() || !matches!(snap.stream, StreamState::Idle | StreamState::Error(_))
    }

    fn apply(&mut self, shelf: Shelf, cx: &mut Context<Self>, change: impl FnOnce(&mut Studio) -> Result<(), String>) {
        self.deleting = None;
        self.error = if shelf == Shelf::Profiles && self.outputting() {
            Some("Stop streaming and recording before changing profiles.".into())
        } else {
            self.engine.edit(change).err()
        };
        cx.notify();
    }

    /// Show the name field, filled with a sensible start.
    fn start_naming(&mut self, shelf: Shelf, naming: Naming, current: &str, window: &mut Window, cx: &mut Context<Self>) {
        let value = match naming {
            Naming::New => String::new(),
            Naming::Duplicate => format!("{current} copy"),
            Naming::Rename => current.to_string(),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        input.update(cx, |s, cx| {
            s.set_value(value, window, cx);
            s.focus(window, cx);
        });
        let enter = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_name(window, cx);
            }
        });
        (self.deleting, self.error) = (None, None);
        self.editor = Some(Editor { shelf, naming, input, _enter: enter });
        cx.notify();
    }

    fn stop_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.editor, self.error) = (None, None);
        self.motion.focus(window, cx);
        cx.notify();
    }

    fn submit_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        let (shelf, naming) = (editor.shelf, editor.naming);
        let name = editor.input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.error = Some("Write a name first.".into());
            cx.notify();
            return;
        }
        let unchanged = naming == Naming::Rename && {
            let studio = self.engine.studio();
            name == match shelf {
                Shelf::Collections => studio.collection.name,
                Shelf::Profiles => studio.profile,
            }
        };
        if !unchanged {
            self.apply(shelf, cx, |s| match (shelf, naming) {
                (Shelf::Collections, Naming::New) => s.new_collection(&name),
                (Shelf::Collections, Naming::Duplicate) => s.duplicate_collection(&name),
                (Shelf::Collections, Naming::Rename) => s.rename_collection(&name),
                (Shelf::Profiles, Naming::New) => s.new_profile(&name),
                (Shelf::Profiles, Naming::Duplicate) => s.duplicate_profile(&name),
                (Shelf::Profiles, Naming::Rename) => s.rename_profile(&name),
            });
        }
        if unchanged || self.error.is_none() {
            self.stop_naming(window, cx);
        }
    }

    fn import(&mut self, shelf: Option<Shelf>, cx: &mut Context<Self>, f: impl FnOnce(&mut Studio) -> Result<ImportReport, String>) {
        // Importing a profile switches to it.
        if shelf != Some(Shelf::Collections) && self.outputting() {
            self.error = Some("Stop streaming and recording before importing profiles.".into());
        } else {
            match self.engine.edit(f) {
                Ok(report) => (self.report, self.error) = (Some(report), None),
                Err(e) => self.error = Some(e),
            }
        }
        cx.notify();
    }

    /// Pick a collection file or a profile folder that is not in the installed OBS.
    fn browse(&mut self, shelf: Shelf, cx: &mut Context<Self>) {
        let folder = shelf == Shelf::Profiles;
        let picked = cx.prompt_for_paths(PathPromptOptions { files: !folder, directories: folder, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update(cx, |this, cx| {
                let Some(path) = paths.first() else { return };
                this.import(Some(shelf), cx, |s| import_one(s, shelf, path));
            });
        })
        .detach();
    }

    // ---- the collections and profiles Live has

    fn column(&self, shelf: Shelf, names: Vec<String>, current: String, locked: bool, cx: &mut Context<Self>) -> Div {
        let (title, holds) = match shelf {
            Shelf::Collections => ("Scene collection", "Scenes, sources, transition and mic filters"),
            Shelf::Profiles => ("Profile", "Output settings, recording folder and stream key"),
        };
        let only_one = names.len() < 2;
        let others: Vec<String> = names.into_iter().filter(|n| *n != current).collect();

        let mut in_use = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(crate::components::ACCENT))
            .bg(rgba(0xe5484d1a))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w(px(0.)).child(heading(current.clone()).text_size(px(15.)).overflow_hidden().whitespace_nowrap()))
                    .child(div().flex_shrink_0().px(px(6.)).py(px(1.)).rounded(px(3.)).bg(rgb(crate::components::ACCENT)).text_color(rgb(0xffffff)).text_size(px(10.)).font_weight(FontWeight::SEMIBOLD).child("IN USE")),
            );
        in_use = match &self.editor {
            Some(editor) if editor.shelf == shelf && editor.naming != Naming::New => {
                let question = if editor.naming == Naming::Rename { format!("Rename \u{201c}{current}\u{201d} to") } else { format!("Name for the copy of \u{201c}{current}\u{201d}") };
                in_use.child(self.name_form(editor, question, locked, cx))
            }
            _ if self.deleting.as_ref().is_some_and(|(s, n)| *s == shelf && *n == current) => {
                let next = others.first().cloned().unwrap_or_default();
                in_use.child(self.confirm_delete(shelf, current.clone(), format!("Live switches to \u{201c}{next}\u{201d}."), locked, cx))
            }
            _ => {
                let noun = shelf.noun();
                let (renamed, copied, doomed) = (current.clone(), current.clone(), current.clone());
                let delete = if only_one {
                    off((shelf.key(), 3usize), "Delete", format!("The only {noun} cannot be deleted"))
                } else if locked {
                    off((shelf.key(), 3usize), "Delete", LOCKED)
                } else {
                    chip((shelf.key(), 3usize), "Delete").help(format!("Delete this {noun} (asks to confirm)")).on_click(cx.listener(move |this, _, _, cx| {
                        (this.editor, this.error) = (None, None);
                        this.deleting = Some((shelf, doomed.clone()));
                        cx.notify();
                    }))
                };
                in_use.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(if locked {
                            off((shelf.key(), 1usize), "Rename", LOCKED)
                        } else {
                            chip((shelf.key(), 1usize), "Rename")
                                .help(format!("Change the name of this {noun}"))
                                .on_click(cx.listener(move |this, _, window, cx| this.start_naming(shelf, Naming::Rename, &renamed, window, cx)))
                        })
                        .child(if locked {
                            off((shelf.key(), 2usize), "Duplicate", LOCKED)
                        } else {
                            chip((shelf.key(), 2usize), "Duplicate")
                                .help(format!("Make a copy of this {noun} and switch to the copy"))
                                .on_click(cx.listener(move |this, _, window, cx| this.start_naming(shelf, Naming::Duplicate, &copied, window, cx)))
                        })
                        .child(delete),
                )
            }
        };

        let mut list = div().id((shelf.key(), 100usize)).flex_1().min_h(px(0.)).overflow_y_scroll().flex().flex_col().gap(px(2.));
        if others.is_empty() {
            list = list.child(note(format!("There is only this {}.", shelf.noun())));
        }
        for (i, name) in others.into_iter().enumerate() {
            if self.deleting.as_ref().is_some_and(|(s, n)| *s == shelf && *n == name) {
                list = list.child(div().flex_shrink_0().p(px(8.)).rounded(px(6.)).bg(rgb(RAISED)).child(self.confirm_delete(shelf, name, String::new(), locked, cx)));
                continue;
            }
            let (chosen, doomed) = (name.clone(), name.clone());
            let switch = if locked {
                off((shelf.key(), 200 + i), "Switch", LOCKED)
            } else {
                chip((shelf.key(), 200 + i), "Switch").help(format!("Use this {} now", shelf.noun())).on_click(cx.listener(move |this, _, window, cx| {
                    let chosen = chosen.clone();
                    if this.editor.as_ref().is_some_and(|e| e.shelf == shelf) {
                        this.stop_naming(window, cx);
                    }
                    this.apply(shelf, cx, move |s| match shelf {
                        Shelf::Collections => s.switch_collection(&chosen),
                        Shelf::Profiles => s.switch_profile(&chosen),
                    });
                }))
            };
            let mut row = div()
                .flex_shrink_0()
                .h(px(30.))
                .pl(px(8.))
                .pr(px(4.))
                .flex()
                .items_center()
                .gap(px(4.))
                .rounded(px(4.))
                .hover(|s| s.bg(rgb(0x27282c)))
                .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(name))
                .child(switch);
            if !locked {
                row = row.child(icon_button((shelf.key(), 300 + i), "trash").help(format!("Delete this {} (asks to confirm)", shelf.noun())).on_click(cx.listener(move |this, _, _, cx| {
                    this.error = None;
                    this.deleting = Some((shelf, doomed.clone()));
                    cx.notify();
                })));
            }
            list = list.child(row);
        }

        let add: AnyElement = match &self.editor {
            Some(editor) if editor.shelf == shelf && editor.naming == Naming::New => {
                let question = format!("Name of the new {}", shelf.noun());
                div().flex_shrink_0().child(self.name_form(editor, question, locked, cx)).into_any_element()
            }
            _ => {
                let label = format!("+ New {}", shelf.noun());
                let button = if locked {
                    off((shelf.key(), 4usize), label, LOCKED)
                } else {
                    let tip = match shelf {
                        Shelf::Collections => "Start an empty scene collection and switch to it",
                        Shelf::Profiles => "Start a profile with default output settings and no stream key, and switch to it",
                    };
                    chip((shelf.key(), 4usize), label).help(tip).on_click(cx.listener(move |this, _, window, cx| this.start_naming(shelf, Naming::New, "", window, cx)))
                };
                div().flex_shrink_0().flex().child(button).into_any_element()
            }
        };

        div()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().flex_shrink_0().flex().flex_col().gap(px(2.)).child(heading(title).text_size(px(13.))).child(note(holds)))
            .child(in_use)
            .child(div().flex_shrink_0().pt(px(4.)).text_size(px(11.)).text_color(rgb(MUTED)).child(format!("Other {}s", shelf.noun())))
            .child(list)
            .child(add)
    }

    fn name_form(&self, editor: &Editor, question: String, locked: bool, cx: &mut Context<Self>) -> Div {
        let shelf = editor.shelf;
        let done = match editor.naming {
            Naming::New => "Create",
            Naming::Duplicate => "Duplicate",
            Naming::Rename => "Rename",
        };
        let confirm = if locked {
            off((shelf.key(), 5usize), done, LOCKED)
        } else {
            primary_button((shelf.key(), 5usize), done)
                .h(px(22.))
                .px(px(8.))
                .help("Use this name (Enter)")
                .on_click(cx.listener(|this, _, window, cx| this.submit_name(window, cx)))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(11.)).child(question))
            .child(Input::new(&editor.input))
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(confirm)
                    .child(chip((shelf.key(), 6usize), "Cancel").help("Leave everything as it is").on_click(cx.listener(|this, _, window, cx| this.stop_naming(window, cx)))),
            )
    }

    fn confirm_delete(&self, shelf: Shelf, name: String, after: String, locked: bool, cx: &mut Context<Self>) -> Div {
        let lost = match shelf {
            Shelf::Collections => "Its scenes and sources are lost.",
            Shelf::Profiles => "Its settings and stream key are lost.",
        };
        let doomed = name.clone();
        let delete = if locked {
            off((shelf.key(), 7usize), "Delete", LOCKED)
        } else {
            primary_button((shelf.key(), 7usize), "Delete")
                .h(px(22.))
                .px(px(8.))
                .help("Delete it for good")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let doomed = doomed.clone();
                    this.apply(shelf, cx, move |s| match shelf {
                        Shelf::Collections => s.remove_collection(&doomed),
                        Shelf::Profiles => s.remove_profile(&doomed),
                    });
                }))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(11.)).child(format!("Delete \u{201c}{name}\u{201d}? {lost} {after}")))
            .child(div().flex().gap(px(4.)).child(delete).child(chip((shelf.key(), 8usize), "Cancel").help("Keep it").on_click(cx.listener(|this, _, _, cx| {
                this.deleting = None;
                cx.notify();
            }))))
    }

    // ---- importing from OBS

    fn obs_group(&self, shelf: Shelf, entries: &[ObsEntry], have: &[String], locked: bool, cx: &mut Context<Self>) -> Div {
        let (title, from, from_tip, key) = match shelf {
            Shelf::Collections => ("Scene collections", "From a file\u{2026}", "Import an OBS scene collection from a file you pick", "obs-col"),
            Shelf::Profiles => ("Profiles", "From a folder\u{2026}", "Import an OBS profile from a folder you pick", "obs-pro"),
        };
        let locked = locked && shelf == Shelf::Profiles;
        let browse = if locked {
            off((key, 0usize), from, LOCKED)
        } else {
            chip((key, 0usize), from).help(from_tip).on_click(cx.listener(move |this, _, _, cx| this.browse(shelf, cx)))
        };
        let mut group = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(LINE))
            .child(div().px(px(10.)).py(px(6.)).flex().items_center().gap(px(8.)).bg(rgb(0x25262a)).child(div().flex_1().child(heading(title))).child(browse));
        if entries.is_empty() {
            group = group.child(div().px(px(10.)).py(px(8.)).child(muted_text("None found in OBS on this PC.")));
        }
        for (i, entry) in entries.iter().enumerate() {
            let present = have.iter().any(|n| n.eq_ignore_ascii_case(&entry.name));
            let path = entry.path.clone();
            let label = if present { "Import a copy" } else { "Import" };
            let button = if locked {
                off((key, i + 1), label, LOCKED)
            } else {
                let tip = if present { "Bring it from OBS again under another name and switch to it" } else { "Copy it from OBS into Live and switch to it" };
                chip((key, i + 1), label).help(tip).on_click(cx.listener(move |this, _, _, cx| {
                    let path = path.clone();
                    this.import(Some(shelf), cx, move |s| import_one(s, shelf, &path));
                }))
            };
            let mut row = div()
                .h(px(32.))
                .flex_shrink_0()
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .border_t_1()
                .border_color(rgb(PANEL))
                .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(entry.name.clone()));
            if present {
                row = row.child(note("Already in Live"));
            }
            group = group.child(row.child(button));
        }
        group
    }

    fn import_view(&self, collections: &[String], profiles: &[String], locked: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut view = div().id("obs-found").flex_1().min_h(px(0.)).overflow_y_scroll().flex().flex_col().gap(px(10.));
        if self.obs.collections.is_empty() && self.obs.profiles.is_empty() {
            view = view.child(muted_text("No OBS installation was found on this PC. You can still pick a file or a folder."));
        }
        view.child(self.obs_group(Shelf::Collections, &self.obs.collections, collections, locked, cx))
            .child(self.obs_group(Shelf::Profiles, &self.obs.profiles, profiles, locked, cx))
    }

    fn report_view(report: &ImportReport) -> Stateful<Div> {
        let mut notes = div().id("lib-notes").flex_1().min_h(px(0.)).overflow_y_scroll().flex().flex_col().gap(px(4.));
        for n in &report.notes {
            notes = notes.child(div().child(format!("\u{2022} {n}")));
        }
        notes
    }

    fn footer(&self, locked: bool, cx: &mut Context<Self>) -> Div {
        if self.report.is_some() {
            return modal::footer()
                .child(chip("lib-more", "Import more").h(px(30.)).help("Go back to what OBS has").on_click(cx.listener(|this, _, _, cx| {
                    (this.report, this.importing) = (None, true);
                    cx.notify();
                })))
                .child(primary_button("lib-done", "Done").help("See your collections and profiles").on_click(cx.listener(|this, _, _, cx| {
                    (this.report, this.importing) = (None, false);
                    cx.notify();
                })));
        }
        if !self.importing {
            return modal::footer()
                .justify_between()
                .child(muted_text("Coming from OBS? Bring your setup over."))
                .child(chip("lib-import", "Import from OBS\u{2026}").h(px(30.)).px(px(14.)).help("See what OBS has and copy it into Live").on_click(cx.listener(|this, _, window, cx| {
                    this.stop_naming(window, cx);
                    (this.deleting, this.importing) = (None, true);
                })));
        }
        let back = chip("lib-back", "\u{2190} Back").h(px(30.)).px(px(14.)).help("Return to your collections and profiles").on_click(cx.listener(|this, _, _, cx| {
            (this.importing, this.error) = (false, None);
            cx.notify();
        }));
        let mut bar = modal::footer().justify_between().child(back);
        if !self.obs.collections.is_empty() || !self.obs.profiles.is_empty() {
            let library = self.obs.clone();
            bar = bar.child(if locked {
                off("obs-all", "Import all new", LOCKED).h(px(30.))
            } else {
                primary_button("obs-all", "Import all new")
                    .help("Import everything Live does not have yet, then use what OBS had selected")
                    .on_click(cx.listener(move |this, _, _, cx| this.import(None, cx, |s| s.import_all(&library))))
            });
        }
        bar
    }
}

/// A button that cannot be used right now; its tooltip says why.
fn off(id: impl Into<gpui_kit::ElementId>, label: impl Into<SharedString>, why: impl Into<SharedString>) -> Stateful<Div> {
    chip(id, label).opacity(0.4).cursor_default().help(why)
}

fn import_one(s: &mut Studio, shelf: Shelf, path: &Path) -> Result<ImportReport, String> {
    match shelf {
        Shelf::Collections => s.import_collection(path),
        Shelf::Profiles => s.import_profile(path),
    }
}

impl Modal for LibraryDialog {
    fn motion(&mut self) -> &mut Motion {
        &mut self.motion
    }

    /// Esc gives up the name being typed or the deletion being asked, before closing the dialog.
    fn key_down(&mut self, e: &gpui_kit::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if e.keystroke.key != "escape" || (self.editor.is_none() && self.deleting.is_none()) {
            return false;
        }
        (self.editor, self.deleting, self.error) = (None, None, None);
        cx.stop_propagation();
        cx.notify();
        true
    }
}

impl Render for LibraryDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.motion.visible() {
            return div().into_any_element();
        }
        let studio = self.engine.studio();
        let (collections, profiles) = (studio.collections(), studio.profiles());
        let locked = self.outputting();
        let mut body = div().flex_1().min_h(px(0.)).flex().flex_col().gap(px(10.)).p(px(16.));
        let (title, subtitle) = if let Some(report) = &self.report {
            body = body.child(Self::report_view(report));
            ("Import result", "What came over from OBS")
        } else if self.importing {
            body = body.child(self.import_view(&collections, &profiles, locked, cx));
            ("Import from OBS", "Copies into Live. OBS itself is not changed.")
        } else {
            let left = self.column(Shelf::Collections, collections, studio.collection.name.clone(), false, cx);
            let right = self.column(Shelf::Profiles, profiles, studio.profile.clone(), locked, cx);
            if locked {
                body = body.child(note("Profiles are locked while streaming or recording."));
            }
            body = body.child(div().flex_1().min_h(px(0.)).flex().gap(px(16.)).child(left).child(div().w(px(1.)).bg(rgb(LINE))).child(right));
            ("Scene collections and profiles", "What you are using now, and what you can switch to")
        };
        if let Some(e) = &self.error {
            body = body.child(error_text(e.clone()));
        }
        let frame = Frame {
            glyph: "layers",
            title: title.into(),
            subtitle: subtitle.into(),
            width: 660.,
            height: Some(560.),
            shade: modal::SHADE,
            body: body.into_any_element(),
            footer: Some(self.footer(locked, cx)),
        };
        self.present(frame, window, cx)
    }
}
