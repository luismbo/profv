//! The menus: of a call node, and of tracks.

use crate::theme::Theme;
use crate::viewer::{Tab, Viewer};
use gpui::{Context, Pixels, Point, anchored, deferred, div, prelude::*, px};
use model::commands::{Command, MAIN_MENU, TRANSFORM_MENU};

pub struct Menu {
    pub position: Point<Pixels>,
    pub kind: MenuKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MenuKind {
    CallNode,
    /// Which tracks to show.
    Tracks,
    /// What to do with a track, an index into those of the timeline.
    Track(usize),
}

/// What the Firefox Profiler calls each transform.
const TRANSFORMS: &[(Command, &str)] = &[
    (Command::MergeFunction, "Merge function"),
    (Command::MergeNode, "Merge node only"),
    (Command::FocusFunction, "Focus on function"),
    (Command::FocusNode, "Focus on subtree only"),
    (Command::CollapseSubtree, "Collapse function"),
    (Command::CollapseGroup, "Collapse"),
    (Command::CollapseRecursion, "Collapse recursion"),
    (Command::CollapseDirectRecursion, "Collapse direct recursion only"),
    (Command::DropFunction, "Drop samples with this function"),
];

pub fn is_transform(command: Command) -> bool {
    TRANSFORMS.iter().any(|(transform, _)| *transform == command)
}

/// The first key of `command`.
fn key_of(command: Command) -> &'static str {
    let items = MAIN_MENU.iter().chain(TRANSFORM_MENU).flat_map(|group| group.items);
    let mut items = items.filter(|item| item.command == command);
    items.next().map_or("", |item| item.keys[0])
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Action {
    Run(Command),
    CopyStack,
    /// Show or hide a track.
    ToggleTrack(usize),
    OnlyTrack(usize),
    ShowAllTracks,
}

impl Viewer {
    pub fn open_menu(&mut self, position: Point<Pixels>) {
        self.menu = Some(Menu { position, kind: MenuKind::CallNode });
    }

    pub fn open_menu_of(&mut self, position: Point<Pixels>, kind: MenuKind) {
        self.menu = Some(Menu { position, kind });
    }

    /// The items of a menu of tracks.
    fn track_items(&self, kind: MenuKind) -> Vec<Vec<(Action, String)>> {
        let tracks = &self.timeline.tracks;
        let all = (Action::ShowAllTracks, "Show all tracks".to_owned());
        match kind {
            MenuKind::Track(i) => {
                let name = tracks[i].long_title(tracks);
                vec![
                    vec![
                        (Action::OnlyTrack(i), format!("Only show “{name}”")),
                        (
                            Action::ToggleTrack(i),
                            match tracks[i].parent {
                                true => format!("Hide “{name}” and its process"),
                                false => format!("Hide “{name}”"),
                            },
                        ),
                    ],
                    vec![all],
                ]
            }
            _ => {
                // Those of a process under its first, as in the timeline.
                let items = tracks.iter().enumerate();
                let items =
                    items.map(|(i, track)| (Action::ToggleTrack(i), track.long_title(tracks)));
                vec![items.collect(), vec![all]]
            }
        }
    }

    /// The parts of the menu, each with its items. Transforms that would do
    /// nothing are left out.
    fn menu_items(&self, kind: MenuKind) -> Vec<Vec<(Action, String)>> {
        if kind != MenuKind::CallNode {
            return self.track_items(kind);
        }
        let Some((selected, ..)) = self.target() else { return Vec::new() };
        let func = &self.state.profile.funcs[selected as usize];
        let nodes = &self.state.view.nodes;
        let (mut recursive, mut direct) = (false, false);
        for id in 0..nodes.len() as u32 {
            if nodes.get(id).item != selected || recursive && direct {
                continue;
            }
            let mut next = nodes.get(id).prefix;
            direct |= next.is_some_and(|caller| nodes.get(caller).item == selected);
            while let Some(caller) = next {
                recursive |= nodes.get(caller).item == selected;
                next = nodes.get(caller).prefix.filter(|_| !recursive);
            }
        }
        let inverted = self.tab == Tab::CallTree && self.tree.is_inverted();
        let own = match self.tab {
            Tab::CallTree => Some((Command::ExpandAll, "Expand all")),
            Tab::FlameGraph => Some((Command::ZoomIn, "Zoom into box")),
            Tab::StackChart => Some((Command::ZoomIntoBox, "Zoom into its time")),
            _ => None,
        };
        let transforms = TRANSFORMS.iter().filter_map(|(command, text)| {
            let text = match command {
                Command::CollapseGroup => format!("{text} {}", func.group.as_ref()?),
                Command::CollapseRecursion if !recursive => return None,
                Command::CollapseDirectRecursion if !direct => return None,
                Command::MergeNode if inverted => return None,
                _ => text.to_string(),
            };
            Some((Action::Run(*command), text))
        });
        let own = own.map(|(command, text)| vec![(Action::Run(command), text.into())]);
        let parts = [
            Some(transforms.collect()),
            own,
            Some(vec![
                (Action::Run(Command::CopyName), "Copy function name".into()),
                (Action::CopyStack, "Copy stack".into()),
            ]),
        ];
        parts.into_iter().flatten().collect()
    }

    pub fn render_menu(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let menu = self.menu.as_ref()?;
        let mut list = div()
            .id("menu")
            .occlude()
            .min_w(px(160.0))
            .max_w(px(600.0))
            .py(px(5.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(theme.menu_border)
            .bg(theme.menu)
            .shadow_lg()
            .text_size(px(12.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
        for (part, items) in self.menu_items(menu.kind).into_iter().enumerate() {
            if part > 0 {
                list = list.child(div().my(px(6.0)).h(px(1.0)).bg(theme.border));
            }
            let (hovered, hovered_text) = (theme.focused_row, theme.focused_text);
            for (i, (action, text)) in items.into_iter().enumerate() {
                // In the menu of tracks, whether it is shown and of a process
                // above.
                let tracks_item = match (menu.kind, action) {
                    (MenuKind::Tracks, Action::ToggleTrack(i)) => {
                        let track = &self.timeline.tracks[i];
                        Some((!track.hidden, track.local()))
                    }
                    _ => None,
                };
                let key = match action {
                    Action::Run(command) => key_of(command),
                    _ => "",
                };
                let item = div()
                    .id(("menu-item", part * 100 + i))
                    .flex()
                    .justify_between()
                    .gap(px(30.0))
                    .px(px(12.0))
                    .py(px(2.0))
                    .whitespace_nowrap()
                    .hover(move |this| this.bg(hovered).text_color(hovered_text))
                    .when_some(tracks_item, |this, (shown, local)| {
                        // Ticked if shown, under its process if of one.
                        this.justify_start()
                            .gap(px(0.0))
                            .child(div().w(px(18.0)).flex_none().child(if shown {
                                "✓"
                            } else {
                                ""
                            }))
                            .when(local, |this| this.child(div().w(px(18.0)).flex_none()))
                    })
                    .child(div().truncate().child(text))
                    .child(div().flex_none().opacity(0.7).child(key))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = None;
                        match action {
                            Action::Run(command) => this.run(command, window, cx),
                            Action::CopyStack => this.copy_stack(cx),
                            Action::ToggleTrack(i) => {
                                let hidden = this.timeline.tracks[i].hidden;
                                this.hide_track(i, !hidden);
                            }
                            Action::OnlyTrack(i) => this.only_track(i),
                            Action::ShowAllTracks => this.show_all_tracks(),
                        }
                        cx.notify();
                    }));
                list = list.child(item);
            }
        }
        let place = anchored().position(menu.position).snap_to_window_with_margin(px(4.0));
        Some(deferred(place.child(list)).with_priority(1))
    }
}
