//! Scene collections and profiles, like OBS's menus of the same names: switch, create, duplicate,
//! rename, remove, and import what the installed OBS has.

use crate::components::{Help as _, LINE, MUTED,chip, error_text, list_row, primary_button};
use crate::modal::{self, Frame, Modal, Motion};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{App, Context, Div, Entity, Global, IntoElement, PathPromptOptions, Render, Subscription, Window, div, prelude::*, px, rgb};
use live_engine::{Engine, ImportReport, ObsLibrary, StreamState, Studio, discover_obs};
use std::{path::Path, sync::Arc};

/// Bumped by whoever wants the dialog open.
#[derive(Default)]
struct LibraryRequest(u64);
impl Global for LibraryRequest {}

pub fn request(cx: &mut App) {
    let next = cx.try_global::<LibraryRequest>().map_or(0, |r| r.0) + 1;
    cx.set_global(LibraryRequest(next));
}

#[derive(Clone, Copy, PartialEq)]
enum Shelf {
    Collections,
    Profiles,
}

#[derive(Clone, Copy)]
enum Action {
    New,
    Duplicate,
    Rename,
    Remove,
}

pub struct LibraryDialog {
    engine: Arc<Engine>,
    motion: Motion,
    obs: ObsLibrary,
    collection_name: Option<Entity<InputState>>,
    profile_name: Option<Entity<InputState>>,
    /// Removal asks for a second click.
    confirm: Option<Shelf>,
    report: Option<ImportReport>,
    error: Option<String>,
    _watch: Subscription,
}

impl LibraryDialog {
    pub fn new(engine: Arc<Engine>, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe_global::<LibraryRequest>(|this, cx| {
            this.motion.show();
            this.obs = discover_obs();
            (this.confirm, this.report, this.error) = (None, None, None);
            cx.notify();
        });
        Self { engine, motion: Motion::default(), obs: ObsLibrary::default(), collection_name: None, profile_name: None, confirm: None, report: None, error: None, _watch: watch }
    }

    /// Profiles set where and how the stream goes out, so they are locked while it does.
    fn outputting(&self) -> bool {
        let snap = self.engine.snapshot();
        snap.recording.is_some() || !matches!(snap.stream, StreamState::Idle | StreamState::Error(_))
    }

    fn apply(&mut self, shelf: Shelf, cx: &mut Context<Self>, change: impl FnOnce(&mut Studio) -> Result<(), String>) {
        self.confirm = None;
        self.error = if shelf == Shelf::Profiles && self.outputting() {
            Some("Stop streaming and recording before changing profiles.".into())
        } else {
            self.engine.edit(change).err()
        };
        cx.notify();
    }

    fn act(&mut self, shelf: Shelf, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(action, Action::Remove) && self.confirm != Some(shelf) {
            self.confirm = Some(shelf);
            cx.notify();
            return;
        }
        let input = match shelf {
            Shelf::Collections => self.collection_name.clone(),
            Shelf::Profiles => self.profile_name.clone(),
        };
        let name = input.as_ref().map(|i| i.read(cx).value().trim().to_string()).unwrap_or_default();
        if name.is_empty() && !matches!(action, Action::Remove) {
            self.error = Some("Write a name first.".into());
            cx.notify();
            return;
        }
        self.apply(shelf, cx, |s| match (shelf, action) {
            (Shelf::Collections, Action::New) => s.new_collection(&name),
            (Shelf::Collections, Action::Duplicate) => s.duplicate_collection(&name),
            (Shelf::Collections, Action::Rename) => s.rename_collection(&name),
            (Shelf::Collections, Action::Remove) => s.remove_collection(&s.collection.name.clone()),
            (Shelf::Profiles, Action::New) => s.new_profile(&name),
            (Shelf::Profiles, Action::Duplicate) => s.duplicate_profile(&name),
            (Shelf::Profiles, Action::Rename) => s.rename_profile(&name),
            (Shelf::Profiles, Action::Remove) => s.remove_profile(&s.profile.clone()),
        });
        if let (None, Some(input)) = (&self.error, input) {
            input.update(cx, |s, cx| s.set_value("", window, cx));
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

    fn column(&mut self, shelf: Shelf, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let studio = self.engine.studio();
        let (title, names, current, key) = match shelf {
            Shelf::Collections => ("Scene Collections", studio.collections(), studio.collection.name.clone(), "col"),
            Shelf::Profiles => ("Profiles", studio.profiles(), studio.profile.clone(), "pro"),
        };
        let slot = match shelf {
            Shelf::Collections => &mut self.collection_name,
            Shelf::Profiles => &mut self.profile_name,
        };
        let input = slot.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("name"))).clone();
        let mut list = div().id((key, 0usize)).h(px(130.)).overflow_y_scroll().flex().flex_col().border_1().border_color(rgb(LINE));
        for (i, name) in names.into_iter().enumerate() {
            let chosen = name.clone();
            list = list.child(
                list_row((key, i + 1), name == current)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let chosen = chosen.clone();
                        this.apply(shelf, cx, move |s| match shelf {
                            Shelf::Collections => s.switch_collection(&chosen),
                            Shelf::Profiles => s.switch_profile(&chosen),
                        });
                    }))
                    .child(name),
            );
        }
        let button = |id: usize, label: &'static str, action: Action, cx: &mut Context<Self>| {
            let tip = match (shelf, action) {
                (Shelf::Collections, Action::New) => "Create an empty collection with the name above and switch to it",
                (Shelf::Profiles, Action::New) => "Create a profile with default output settings and the name above",
                (Shelf::Collections, Action::Duplicate) => "Copy the current collection under the name above and switch to it",
                (Shelf::Profiles, Action::Duplicate) => "Copy the current profile under the name above and switch to it",
                (_, Action::Rename) => "Give the current one the name written above",
                (_, Action::Remove) => "Delete the current one (asks for a second click)",
            };
            chip((key, 1000 + id), label).help(tip).on_click(cx.listener(move |this, _, window, cx| this.act(shelf, action, window, cx)))
        };
        let remove = if self.confirm == Some(shelf) { "Click again to remove" } else { "Remove" };
        div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(title)
            .child(list)
            .child(Input::new(&input))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .child(button(0, "New", Action::New, cx))
                    .child(button(1, "Duplicate", Action::Duplicate, cx))
                    .child(button(2, "Rename", Action::Rename, cx))
                    .child(button(3, remove, Action::Remove, cx)),
            )
    }

    fn from_obs(&mut self, cx: &mut Context<Self>) -> Div {
        let mut found = div().id("obs-found").flex_1().min_h(px(0.)).overflow_y_scroll().flex().flex_col();
        let entries = self
            .obs
            .collections
            .iter()
            .map(|e| (Shelf::Collections, e.clone()))
            .chain(self.obs.profiles.iter().map(|e| (Shelf::Profiles, e.clone())));
        for (i, (shelf, entry)) in entries.enumerate() {
            let kind = if shelf == Shelf::Collections { "Scene collection" } else { "Profile" };
            let path = entry.path.clone();
            found = found.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .py(px(2.))
                    .child(div().w(px(110.)).text_color(rgb(MUTED)).text_size(px(11.)).child(kind))
                    .child(div().flex_1().child(entry.name))
                    .child(chip(("obs-one", i), "Import").help("Copy it from OBS into Live and switch to it").on_click(cx.listener(move |this, _, _, cx| {
                        let path = path.clone();
                        this.import(Some(shelf), cx, move |s| import_one(s, shelf, &path));
                    }))),
            );
        }
        if self.obs.collections.is_empty() && self.obs.profiles.is_empty() {
            found = found.child(div().text_color(rgb(MUTED)).child("No OBS installation was found on this PC."));
        }
        let library = self.obs.clone();
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child("Import from OBS")
            .child(found)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(primary_button("obs-all", "Import everything").help("Import every OBS collection and profile Live does not have yet").on_click(cx.listener(move |this, _, _, cx| this.import(None, cx, |s| s.import_all(&library)))))
                    .child(chip("obs-file", "Collection file\u{2026}").help("Import an OBS scene collection from a file you pick").on_click(cx.listener(|this, _, _, cx| this.browse(Shelf::Collections, cx))))
                    .child(chip("obs-folder", "Profile folder\u{2026}").help("Import an OBS profile from a folder you pick").on_click(cx.listener(|this, _, _, cx| this.browse(Shelf::Profiles, cx)))),
            )
    }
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
}

impl Render for LibraryDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.motion.visible() {
            return div().into_any_element();
        }
        let mut body = div().flex_1().min_h(px(0.)).flex().flex_col().gap(px(10.)).p(px(12.));
        if let Some(report) = &self.report {
            let mut notes = div().id("lib-notes").flex_1().min_h(px(0.)).overflow_y_scroll().flex().flex_col().gap(px(4.));
            for n in &report.notes {
                notes = notes.child(div().child(format!("\u{2022} {n}")));
            }
            body = body.child("Import result").child(notes).child(div().flex().justify_end().child(chip("lib-back", "Back").on_click(cx.listener(|this, _, _, cx| {
                this.report = None;
                cx.notify();
            }))));
        } else {
            let collections = self.column(Shelf::Collections, window, cx);
            let profiles = self.column(Shelf::Profiles, window, cx);
            body = body.child(div().flex().gap(px(12.)).child(collections).child(profiles)).child(self.from_obs(cx));
        }
        if let Some(e) = &self.error {
            body = body.child(error_text(e.clone()));
        }
        let frame = Frame {
            glyph: "layers",
            title: "Scene collections and profiles".into(),
            subtitle: "Switch, create and import from OBS".into(),
            width: 660.,
            height: Some(624.),
            shade: modal::SHADE,
            body: body.into_any_element(),
            footer: None,
        };
        self.present(frame, window, cx)
    }
}
