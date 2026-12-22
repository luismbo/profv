//! The commands of the interactive interfaces, from which come their keys and
//! menus. Keys are named as in Emacs.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    CallTree,
    FlameGraph,
    FunctionList,
    Callers,
    StackChart,
    MarkerChart,
    MarkerTable,
    NetworkChart,
    ZoomIntoBox,
    ChartMarkers,
    ZoomIntoMarker,
    SelectMarkerTime,
    SelectFromStart,
    SelectFromEnd,
    SelectToStart,
    SelectToEnd,
    Timeline,
    OtherView,
    EarlierTime,
    LaterTime,
    ExtendEarlier,
    ExtendLater,
    MarkTime,
    ZoomTime,
    UndoTime,
    ShowThread,
    Describe,
    CopyName,
    ViewSource,
    EditLine,
    ViewAssembly,
    Export,
    SideGraphs,
    Filter,
    /// Show all frames, then the program's code only, then native code only.
    CycleOnly,
    Search,
    NextMatch,
    PreviousMatch,
    SelectThread,
    UndoTransform,
    UndoSeveral,
    MainMenu,
    TransformMenu,
    FocusFunction,
    FocusNode,
    MergeFunction,
    MergeNode,
    DropFunction,
    CollapseSubtree,
    CollapseRecursion,
    CollapseDirectRecursion,
    CollapseGroup,
    Toggle,
    CycleTree,
    ExpandAll,
    ExpandOrNext,
    CollapseOrParent,
    Parent,
    Invert,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    ZoomBack,
    ZoomForward,
    NextBox,
    PreviousBox,
    Flip,
    Sort,
    ShowSelected,
    Back,
    Down,
    Up,
    PageDown,
    PageUp,
    First,
    Last,
    Quit,
}

/// Where a command can be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Anywhere,
    CallTree,
    FlameGraph,
    FunctionList,
    Callers,
    StackChart,
    MarkerChart,
    MarkerTable,
    NetworkChart,
    Timeline,
    Source,
}

#[derive(Clone, Copy)]
pub struct Item {
    /// The first one is shown in menus.
    pub keys: &'static [&'static str],
    pub text: &'static str,
    pub command: Command,
}

pub struct Group {
    pub title: &'static str,
    pub place: Place,
    pub items: &'static [Item],
}

const fn item(keys: &'static [&'static str], text: &'static str, command: Command) -> Item {
    Item { keys, text, command }
}

/// What to do with the time of a marker.
const MARKER_TIME: [Item; 7] = [
    item(&["RET"], "zoom into its time", Command::ZoomIntoMarker),
    item(&["SPC"], "select its time", Command::SelectMarkerTime),
    item(&["["], "select from its start", Command::SelectFromStart),
    item(&["}"], "select from its end", Command::SelectFromEnd),
    item(&["{"], "select up to its start", Command::SelectToStart),
    item(&["]"], "select up to its end", Command::SelectToEnd),
    item(&["u", "^"], "undo selection or zoom", Command::UndoTime),
];

pub const MAIN_MENU: &[Group] = &[
    Group {
        title: "Views",
        place: Place::Anywhere,
        items: &[
            item(&["1"], "call tree", Command::CallTree),
            item(&["2"], "flame graph", Command::FlameGraph),
            item(&["3"], "function list", Command::FunctionList),
            item(&["4"], "stack chart", Command::StackChart),
            item(&["5"], "marker chart", Command::MarkerChart),
            item(&["6"], "marker table", Command::MarkerTable),
            item(&["7"], "network chart", Command::NetworkChart),
            item(&["S"], "callers and callees", Command::Callers),
            item(&["0"], "timeline", Command::Timeline),
            item(&["o"], "go to timeline, or back", Command::OtherView),
        ],
    },
    Group {
        title: "Samples",
        place: Place::Anywhere,
        items: &[
            item(&["/"], "filter...", Command::Filter),
            item(&["J"], "all, own code or native", Command::CycleOnly),
            item(&["s"], "search...", Command::Search),
            item(&["T"], "thread...", Command::SelectThread),
            item(&["x"], "transform...", Command::TransformMenu),
            item(&["DEL"], "undo transform", Command::UndoTransform),
            item(&["B"], "undo several...", Command::UndoSeveral),
            item(&["E"], "export...", Command::Export),
        ],
    },
    Group {
        title: "Selected",
        place: Place::Anywhere,
        items: &[
            item(&["="], "describe function", Command::Describe),
            item(&["v", "M-."], "view source", Command::ViewSource),
            item(&["w"], "copy name", Command::CopyName),
        ],
    },
    Group {
        title: "Call tree",
        place: Place::CallTree,
        items: &[
            item(&["TAB", "RET", "SPC"], "expand or collapse", Command::Toggle),
            item(&["S-TAB"], "cycle whole tree", Command::CycleTree),
            item(&["*"], "expand all below", Command::ExpandAll),
            item(&["i"], "inverted", Command::Invert),
            item(&["u", "^"], "go to caller", Command::Parent),
            item(&["<right>", "+"], "expand, or go to callee", Command::ExpandOrNext),
            item(&["<left>", "-"], "collapse, or go to caller", Command::CollapseOrParent),
            item(&["M-n"], "next match", Command::NextMatch),
            item(&["M-p"], "previous match", Command::PreviousMatch),
        ],
    },
    Group {
        title: "Flame graph",
        place: Place::FlameGraph,
        items: &[
            item(&["RET", "SPC"], "zoom in", Command::ZoomIn),
            item(&["u", "^"], "zoom out", Command::ZoomOut),
            item(&["t"], "reset zoom", Command::ResetZoom),
            item(&["[", "l"], "previous zoom", Command::ZoomBack),
            item(&["]"], "next zoom", Command::ZoomForward),
            item(&["<right>", "TAB"], "next box", Command::NextBox),
            item(&["<left>", "S-TAB"], "previous box", Command::PreviousBox),
            item(&["i"], "outermost at the bottom", Command::Flip),
            item(&["M-n"], "next match", Command::NextMatch),
            item(&["M-p"], "previous match", Command::PreviousMatch),
        ],
    },
    Group {
        title: "Function list",
        place: Place::FunctionList,
        items: &[
            item(&["RET", "SPC"], "callers and callees", Command::ShowSelected),
            item(&["O"], "sort by next column", Command::Sort),
        ],
    },
    Group {
        title: "Callers and callees",
        place: Place::Callers,
        items: &[
            item(&["RET", "SPC"], "those of this function", Command::ShowSelected),
            item(&["u", "l"], "go back", Command::Back),
            item(&["|"], "as flame graphs", Command::SideGraphs),
            item(&["<right>", "TAB"], "next box", Command::NextBox),
            item(&["<left>", "S-TAB"], "previous box", Command::PreviousBox),
        ],
    },
    Group {
        title: "Source",
        place: Place::Source,
        items: &[
            item(&["RET", "SPC"], "edit at this line", Command::EditLine),
            item(&["a"], "assembly or source", Command::ViewAssembly),
            item(&["u", "l"], "go back", Command::Back),
        ],
    },
    Group {
        title: "Stack chart",
        place: Place::StackChart,
        items: &[
            item(&["RET", "SPC"], "zoom into its time", Command::ZoomIntoBox),
            item(&["u", "^"], "undo zoom or selection", Command::UndoTime),
            item(&["<right>", "TAB"], "next box", Command::NextBox),
            item(&["<left>", "S-TAB"], "previous box", Command::PreviousBox),
            item(&["e"], "markers above", Command::ChartMarkers),
        ],
    },
    Group {
        title: "Marker chart",
        place: Place::MarkerChart,
        items: &[
            item(&["<right>", "TAB"], "next in its row", Command::NextBox),
            item(&["<left>", "S-TAB"], "previous in its row", Command::PreviousBox),
            MARKER_TIME[0],
            MARKER_TIME[1],
            MARKER_TIME[2],
            MARKER_TIME[3],
            MARKER_TIME[4],
            MARKER_TIME[5],
            MARKER_TIME[6],
        ],
    },
    Group {
        title: "Marker table",
        place: Place::MarkerTable,
        items: &[
            item(&["O"], "sort by next column", Command::Sort),
            MARKER_TIME[0],
            MARKER_TIME[1],
            MARKER_TIME[2],
            MARKER_TIME[3],
            MARKER_TIME[4],
            MARKER_TIME[5],
            MARKER_TIME[6],
        ],
    },
    Group { title: "Network chart", place: Place::NetworkChart, items: &MARKER_TIME },
    Group {
        title: "Timeline",
        place: Place::Timeline,
        items: &[
            item(&["<right>", "C-f"], "later", Command::LaterTime),
            item(&["<left>", "C-b"], "earlier", Command::EarlierTime),
            item(&["S-<right>"], "select later time", Command::ExtendLater),
            item(&["S-<left>"], "select earlier time", Command::ExtendEarlier),
            item(&["C-SPC"], "start or stop selecting", Command::MarkTime),
            item(&["RET"], "zoom into selection", Command::ZoomTime),
            item(&["u", "l", "^"], "undo selection or zoom", Command::UndoTime),
            item(&["SPC"], "only this thread, or all", Command::ShowThread),
        ],
    },
    Group {
        title: "Move",
        place: Place::Anywhere,
        items: &[
            item(&["n", "<down>", "j", "C-n"], "down", Command::Down),
            item(&["p", "<up>", "k", "C-p"], "up", Command::Up),
            item(&["<next>", "C-v"], "next page", Command::PageDown),
            item(&["<prior>", "M-v"], "previous page", Command::PageUp),
            item(&["<", "<home>", "M-<"], "first", Command::First),
            item(&[">", "<end>", "M->"], "last", Command::Last),
            item(&["?"], "this menu", Command::MainMenu),
            item(&["q"], "quit", Command::Quit),
        ],
    },
];

pub const TRANSFORM_MENU: &[Group] = &[
    Group {
        title: "Focus and merge",
        place: Place::Anywhere,
        items: &[
            item(&["f"], "focus on function", Command::FocusFunction),
            item(&["F"], "focus on call node", Command::FocusNode),
            item(&["m"], "merge function into callers", Command::MergeFunction),
            item(&["M"], "merge call node", Command::MergeNode),
        ],
    },
    Group {
        title: "Drop and collapse",
        place: Place::Anywhere,
        items: &[
            item(&["d"], "drop samples with function", Command::DropFunction),
            item(&["c"], "collapse what it calls", Command::CollapseSubtree),
            item(&["r"], "collapse recursion", Command::CollapseRecursion),
            item(&["R"], "collapse direct recursion", Command::CollapseDirectRecursion),
            item(&["C"], "collapse group", Command::CollapseGroup),
        ],
    },
];

/// The command of `key` in the groups of `menu` that work at `place`.
pub fn find(menu: &[Group], place: Place, key: &str) -> Option<Command> {
    let groups = menu.iter().filter(|g| g.place == Place::Anywhere || g.place == place);
    groups.flat_map(|g| g.items).find(|item| item.keys.contains(&key)).map(|item| item.command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_do_not_clash() {
        for place in [
            Place::CallTree,
            Place::FlameGraph,
            Place::FunctionList,
            Place::Callers,
            Place::StackChart,
            Place::MarkerChart,
            Place::MarkerTable,
            Place::NetworkChart,
            Place::Timeline,
            Place::Source,
        ] {
            let groups = MAIN_MENU.iter().chain(TRANSFORM_MENU);
            let mut keys: Vec<_> = groups
                .filter(|g| g.place == Place::Anywhere || g.place == place)
                .flat_map(|g| g.items.iter().flat_map(|item| item.keys))
                .collect();
            let count = keys.len();
            keys.sort();
            keys.dedup();
            assert_eq!(keys.len(), count, "{place:?}");
        }
    }
}
