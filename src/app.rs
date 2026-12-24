//! The application: panels, command line, hot keys and file operation dialogs.

use crate::archive::{self, ExtractRequest, Format, ScratchDir, FORMATS};
use crate::assoc::{self, Associations, Slot};
use crate::autocomplete;
use crate::dialog::{self, Field, Form};
use crate::editor::{self, Clipboard, EditorContext, EditorExit};
use crate::findlist::{Command, FindList, Found};
use crate::fsops::{
    self, AttrChange, CopyOptions, DeleteAsk, DeleteChoice, ErrorChoice, OpSummary, OpUi,
    OverwriteChoice, Progress, Totals, TrashChoice,
};
use crate::highlight::{self, Highlight};
use crate::history::{History, Kind};
use crate::input;
use crate::lineedit::LineEdit;
use crate::panel::{Panel, Sort, View};
use crate::screen::{
    self, fit, fit_left, str_width, theme, Input, Key, KeyBars, Screen, Tui, ALT, CTRL, NONE, SHIFT,
};
use crate::shell::{self, Shell};
use crate::util;
use crate::viewer::{self, ViewerExit};
use crossterm::{
    cursor,
    event::{
        self, Event, KeyCode, KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
        PushKeyboardEnhancementFlags,
    },
    execute,
    style::Print,
    terminal,
};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HISTORY_LIMIT: usize = 200;
const TICK: Duration = Duration::from_millis(1000);
const OP_TICK: Duration = Duration::from_millis(30);

/// What the inactive panel shows instead of files.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    None,
    Info,
    QuickView,
}

/// Every command reachable from the keyboard or the F9 menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    View,
    Edit,
    NewFile,
    Copy,
    CopyHere,
    Move,
    RenameHere,
    Link,
    MkDir,
    Trash,
    DeletePermanently,
    Attributes,
    SelectGroup,
    UnselectGroup,
    InvertSelection,
    SelectAll,
    Highlighting,
    FileAssociations,
    /// Alt+F3: the associated or external viewer.
    ViewAlt,
    /// Alt+F4: the associated or external editor.
    EditAlt,
    /// Ctrl+Shift+F3: the internal viewer, whatever the associations.
    ViewInternal,
    /// Ctrl+Shift+F4: the internal editor, whatever the associations.
    EditInternal,
    /// Ctrl+Shift+PgDn: open the archive, whatever the associations.
    OpenArchive,
    ClearSelection,
    FindFiles,
    CommandHistory,
    FolderHistory,
    ViewHistory,
    SwapPanels,
    TogglePanels,
    ToggleLeft,
    ToggleRight,
    ToggleInactive,
    ToggleHidden,
    ToggleKeybar,
    Console,
    Reread,
    Location(usize),
    SetView(View),
    SetSort(Sort),
    SortMenu,
    Info,
    QuickView,
    Help,
    About,
    DeleteCurrent,
    ArchiveAdd,
    ArchiveExtract,
    ArchiveCommands,
    Quit,
}

type MenuItem = (&'static str, &'static str, Action);

fn panel_menu() -> Vec<MenuItem> {
    vec![
        ("Brief", "Ctrl+1", Action::SetView(View::Brief)),
        ("Medium", "Ctrl+2", Action::SetView(View::Medium)),
        ("Full", "Ctrl+3", Action::SetView(View::Full)),
        ("Wide", "Ctrl+4", Action::SetView(View::Wide)),
        ("Info panel", "Ctrl+L", Action::Info),
        ("Quick view", "Ctrl+Q", Action::QuickView),
        ("Sort modes", "Ctrl+F12", Action::SortMenu),
        ("Show hidden files", "Ctrl+H", Action::ToggleHidden),
        ("Re-read", "Ctrl+R", Action::Reread),
    ]
}

fn files_menu() -> Vec<MenuItem> {
    vec![
        ("View", "F3", Action::View),
        ("Edit", "F4", Action::Edit),
        ("View with alternative", "Alt+F3", Action::ViewAlt),
        ("Edit with alternative", "Alt+F4", Action::EditAlt),
        (
            "View in internal viewer",
            "Ctrl+Shift+F3",
            Action::ViewInternal,
        ),
        (
            "Edit in internal editor",
            "Ctrl+Shift+F4",
            Action::EditInternal,
        ),
        ("Open as archive", "Ctrl+Shift+PgDn", Action::OpenArchive),
        ("New file", "Shift+F4", Action::NewFile),
        ("Copy", "F5", Action::Copy),
        ("Copy here", "Shift+F5", Action::CopyHere),
        ("Rename or move", "F6", Action::Move),
        ("Rename", "Shift+F6", Action::RenameHere),
        ("Create link", "Alt+F6", Action::Link),
        ("Make folder", "F7", Action::MkDir),
        ("Delete to trash", "F8", Action::Trash),
        (
            "Delete item under cursor",
            "Shift+F8",
            Action::DeleteCurrent,
        ),
        ("Delete permanently", "Shift+Del", Action::DeletePermanently),
        ("File attributes", "Ctrl+A", Action::Attributes),
        ("Select group", "+", Action::SelectGroup),
        ("Unselect group", "-", Action::UnselectGroup),
        ("Invert selection", "*", Action::InvertSelection),
        ("Select all", "Ctrl+Shift+A", Action::SelectAll),
        ("Clear selection", "Menu", Action::ClearSelection),
        ("Add to archive", "Shift+F1", Action::ArchiveAdd),
        ("Extract from archive", "Shift+F2", Action::ArchiveExtract),
        ("Archive commands", "Shift+F3", Action::ArchiveCommands),
    ]
}

fn commands_menu() -> Vec<MenuItem> {
    vec![
        ("Find files", "Alt+F7", Action::FindFiles),
        ("Command history", "Alt+F8", Action::CommandHistory),
        ("View history", "Alt+F11", Action::ViewHistory),
        ("Folder history", "Alt+F12", Action::FolderHistory),
        ("Swap panels", "Ctrl+U", Action::SwapPanels),
        ("Panels on/off", "Ctrl+O", Action::Console),
        ("Inactive panel on/off", "Ctrl+P", Action::ToggleInactive),
        ("Left panel on/off", "Ctrl+F1", Action::ToggleLeft),
        ("Right panel on/off", "Ctrl+F2", Action::ToggleRight),
        ("Key bar on/off", "Ctrl+B", Action::ToggleKeybar),
        ("Files highlighting", "F9", Action::Highlighting),
        ("File associations", "F9", Action::FileAssociations),
        ("Help", "F1", Action::Help),
        ("Version information", "far:about", Action::About),
        ("Quit", "F10", Action::Quit),
    ]
}

const HELP: &[(&str, &str)] = &[
    ("F9, Commands", "Files highlighting: edit the colour groups"),
    ("F9, Commands", "File associations: commands for file masks"),
    ("Alt+F3, Alt+F4", "Associated, else $PAGER or $EDITOR"),
    (
        "Ctrl+Shift+F3, F4",
        "Internal viewer, editor, ignoring associations",
    ),
    ("Ctrl+Shift+PgDn", "Open the archive, ignoring associations"),
    ("far:about", "Version information, typed as a command"),
    ("Ctrl+C", "Clear the command line, or cancel an operation"),
    ("Archives", ""),
    (
        "Enter, Ctrl+PgDn",
        "Open the archive under the cursor, also inside an archive",
    ),
    ("Ctrl+PgUp", "Go up, leaving the archive at its top"),
    ("Shift+F1", "Add the selection to an archive"),
    ("Shift+F2", "Extract the chosen archives"),
    ("Shift+F3", "Archive commands: test"),
    ("F5", "Extract from, or add to, the open archive"),
    ("F6", "Extract and remove, or add and remove"),
    ("F3, F4", "View or edit a temporary copy of a file"),
    ("F7, F8", "Make a folder, delete, inside the archive"),
    ("", ""),
    ("Panels", ""),
    ("Tab", "Other panel"),
    (
        "Enter",
        "Open folder, run program, open a document in its application",
    ),
    (
        "Shift+Enter",
        "Open the file or folder in the desktop's application",
    ),
    ("Ins, Shift+arrows", "Select"),
    ("+  -  *", "Select group, unselect group, invert"),
    (
        "Alt+letter",
        "Quick search; Ctrl+Enter finds the next match",
    ),
    ("Ctrl+PgUp, Ctrl+PgDn", "Parent folder, enter folder"),
    ("Ctrl+\\", "Root folder"),
    ("Ctrl+O", "Show or hide panels (console)"),
    ("Ctrl+P", "Hide or show the inactive panel"),
    ("Ctrl+F1, Ctrl+F2", "Hide or show left, right panel"),
    ("Ctrl+U", "Swap panels"),
    ("Ctrl+L, Ctrl+Q", "Info panel, quick view"),
    ("Ctrl+R", "Re-read"),
    ("Ctrl+H", "Show or hide hidden files"),
    ("Ctrl+1..4", "View mode (also in the F9 menu)"),
    (
        "Ctrl+F3..F11",
        "Sort; repeat to reverse. Ctrl+F12: sort menu",
    ),
    ("Alt+F1, Alt+F2", "Change location of left, right panel"),
    ("F9", "Menu"),
    ("", ""),
    ("File operations", ""),
    ("F3, F4", "View, edit"),
    ("Shift+F4", "Edit a new file"),
    ("F5, Shift+F5", "Copy, copy under the cursor only"),
    (
        "F6, Shift+F6",
        "Rename or move, rename under the cursor only",
    ),
    ("Alt+F6", "Create a symbolic or hard link"),
    ("F7", "Make folder"),
    ("F8, Del", "Delete to trash"),
    ("Shift+F8", "Delete the item under the cursor to the trash"),
    ("Shift+Del", "Delete permanently"),
    ("Ctrl+A", "Permissions and owner"),
    ("Alt+F7", "Find files"),
    ("", ""),
    ("Command line", ""),
    ("Ctrl+Enter", "Insert file name"),
    ("Ctrl+F", "Insert full path"),
    ("Ctrl+[, Ctrl+]", "Insert path of left, right panel"),
    ("Ctrl+E, Ctrl+X", "Previous, next command"),
    ("Ctrl+Space", "List matching commands and names"),
    ("Ctrl+End", "Complete from command history"),
    ("Alt+F8", "Command history"),
    ("Alt+F11, Alt+F12", "View history, folder history"),
    ("Ctrl+Y, Esc", "Clear"),
    ("Ctrl+Ins, Alt+Ins", "Copy names, copy full paths"),
];

/// Far's labels from `FarEng.lng`, for the keys that exist here. Every label
/// must be a bound key: see `every_key_bar_label_is_a_bound_key`.
const PANEL_KEYS: KeyBars = KeyBars {
    plain: [
        "Help", "", "View", "Edit", "Copy", "RenMov", "MkFold", "Delete", "ConfMn", "Quit", "", "",
    ],
    shift: [
        "Add", "Extrct", "ArcCmd", "Edit…", "Copy", "Rename", "", "Delete", "", "", "", "",
    ],
    alt: [
        "Left", "Right", "View", "Edit", "", "MkLink", "Find", "Histry", "", "", "ViewHs", "FoldHs",
    ],
    ctrl: [
        "Left", "Right", "Name", "Extens", "Write", "Size", "Unsort", "Creatn", "Access", "",
        "Owner", "Sort",
    ],
};

enum ToUi {
    Progress(Progress),
    Overwrite(PathBuf, PathBuf),
    Error(PathBuf, String),
    Trash(PathBuf),
    ConfirmDelete(PathBuf, DeleteAsk),
    Done(OpSummary),
}

enum Reply {
    Overwrite(OverwriteChoice),
    Error(ErrorChoice),
    Trash(TrashChoice),
    Delete(DeleteChoice),
}

/// Connects a worker thread to the dialogs on the UI thread.
struct ChannelUi {
    tx: Sender<ToUi>,
    rx: Receiver<Reply>,
    cancel: Arc<AtomicBool>,
    last: Option<Instant>,
}

impl OpUi for ChannelUi {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn progress(&mut self, progress: &Progress) {
        let due = self.last.is_none_or(|t| t.elapsed() >= OP_TICK);
        if due {
            self.last = Some(Instant::now());
            let _ = self.tx.send(ToUi::Progress(progress.clone()));
        }
    }

    fn overwrite(&mut self, src: &Path, dst: &Path) -> OverwriteChoice {
        let _ = self.tx.send(ToUi::Overwrite(src.into(), dst.into()));
        match self.rx.recv() {
            Ok(Reply::Overwrite(choice)) => choice,
            _ => OverwriteChoice::Cancel,
        }
    }

    fn error(&mut self, path: &Path, message: &str) -> ErrorChoice {
        let _ = self.tx.send(ToUi::Error(path.into(), message.into()));
        match self.rx.recv() {
            Ok(Reply::Error(choice)) => choice,
            _ => ErrorChoice::Cancel,
        }
    }

    fn confirm_delete(&mut self, path: &Path, ask: DeleteAsk) -> DeleteChoice {
        let _ = self.tx.send(ToUi::ConfirmDelete(path.to_path_buf(), ask));
        match self.rx.recv() {
            Ok(Reply::Delete(choice)) => choice,
            _ => DeleteChoice::Cancel,
        }
    }

    fn trash_fallback(&mut self, path: &Path) -> TrashChoice {
        let _ = self.tx.send(ToUi::Trash(path.into()));
        match self.rx.recv() {
            Ok(Reply::Trash(choice)) => choice,
            _ => TrashChoice::Cancel,
        }
    }
}

/// Quotes a string for bash.
pub fn shell_quote(text: &str) -> String {
    let safe = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./+=:,@%".contains(c));
    if safe {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// Lists mount points worth offering in the location menu.
fn mount_points() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(text) = fs::read_to_string("/proc/mounts") else {
        return found;
    };
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(device), Some(point), Some(kind)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let real = device.starts_with("/dev/")
            || matches!(
                kind,
                "9p" | "drvfs" | "nfs" | "nfs4" | "cifs" | "fuse.sshfs"
            );
        let point = point.replace("\\040", " ");
        let hidden = point.starts_with("/usr/lib/wsl")
            || point.starts_with("/snap")
            || point.starts_with("/boot")
            || point.starts_with("/proc")
            || point.starts_with("/sys")
            || point.starts_with("/dev")
            || point.starts_with("/run")
            || point.starts_with("/init")
            || point.starts_with("/mnt/wsl");
        if real && !hidden && point != "/" {
            found.push(PathBuf::from(point));
        }
    }
    found.sort();
    found.dedup();
    found
}

struct App {
    tui: Tui,
    panels: [Panel; 2],
    active: usize,
    cmd: LineEdit,
    quick: Option<String>,
    overlay: Overlay,
    keybar: bool,
    history: Vec<String>,
    history_pos: Option<usize>,
    /// Far's AutoComplete list for the command line, while it is open.
    suggest: Option<autocomplete::List>,
    /// The command line text was typed by the last key, which opens the list.
    typed: bool,
    /// Commands on `PATH`, for the list.
    commands: autocomplete::Commands,
    /// Ctrl+End: the text it completes, and the text it put on the line.
    ctrl_end: Option<(String, String)>,
    /// Ctrl+O was pressed on the console.
    leave_console: bool,
    /// Rows above the console's command line given to the AutoComplete box.
    console_rows: u16,
    folders: Vec<PathBuf>,
    viewed: Vec<(PathBuf, bool)>,
    clipboard: Clipboard,
    shell: Shell,
    quit: bool,
    /// Archive entries unpacked for association commands. They are kept until
    /// no panel shows their archive, because the program may still be using
    /// them, and then offered back to the archive if they changed.
    arc_copies: Vec<ArcCopy>,
    masks: String,
    /// Far's file associations, from their settings file.
    assoc: Associations,
    find_mask: String,
    find_text: String,
    db: Rc<History>,
}

/// An archive entry unpacked for an association command. It is kept until
/// far quits, because the program the command started may still have it open
/// after the archive is left.
struct ArcCopy {
    /// Holds the copy; dropping it removes the copy.
    scratch: ScratchDir,
    /// The unpacked file.
    path: PathBuf,
    /// Its stamp when last looked at.
    stamp: Option<FileStamp>,
    /// The archive, its format and the folder in it the entry is in.
    file: PathBuf,
    format: Format,
    folder: String,
    /// The archive's stamp when the entry was unpacked or last put back, to
    /// warn before an older copy replaces newer changes.
    archive_stamp: Option<FileStamp>,
    /// Why the archive cannot be changed, if it cannot.
    read_only: Option<&'static str>,
    /// The copy holds changes that are not in the archive.
    unsaved: bool,
}

type FileStamp = (u64, std::time::SystemTime);

/// The size and modification time of `path`, to tell whether it changed.
/// Unlike the panel's stamp this keeps fractions of a second, so a quick
/// save of the same size is still seen.
fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// What became of a changed archive entry offered back to its archive.
#[derive(PartialEq, Eq)]
enum OfferBack {
    Updated,
    Discarded,
    Failed,
}

/// Runs the file manager until the user quits.
pub fn run(left: Option<OsString>, right: Option<OsString>) -> io::Result<()> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    // Prefer the logical path, which keeps symbolic link names in the title.
    let start = std::env::var_os("PWD")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && same_dir(p, &cwd))
        .unwrap_or(cwd);
    let resolve = |arg: Option<OsString>| -> PathBuf {
        arg.map_or_else(
            || start.clone(),
            |raw| match raw.to_str() {
                Some(text) => util::normalize(&util::resolve_path(&start, text)),
                None => util::normalize(&start.join(&raw)),
            },
        )
    };
    let (left, right) = (resolve(left), resolve(right));
    screen::install_panic_hook();
    screen::install_signal_restore();
    let shell = Shell::new()?;
    // Far greets the console with its version, where Ctrl+O shows it later.
    println!("{}", version_line());
    let tui = Tui::new()?;
    let db = Rc::new(History::open_default());
    let oldest_first = |kind| -> Vec<String> {
        let mut items = db.list(kind);
        items.truncate(HISTORY_LIMIT);
        items.reverse();
        items
    };
    let history = oldest_first(Kind::Command);
    let mut folders: Vec<PathBuf> = oldest_first(Kind::Folder)
        .into_iter()
        .map(PathBuf::from)
        .collect();
    folders.retain(|p| p != &left);
    folders.push(left.clone());
    let viewed: Vec<(PathBuf, bool)> = oldest_first(Kind::View)
        .iter()
        .filter_map(|item| {
            let (tag, path) = item.split_once(':')?;
            Some((PathBuf::from(path), tag == "e"))
        })
        .collect();
    let mut app = App {
        tui,
        panels: [Panel::new(left.clone()), Panel::new(right.clone())],
        active: 0,
        cmd: LineEdit::new(),
        quick: None,
        overlay: Overlay::None,
        keybar: true,
        history,
        history_pos: None,
        suggest: None,
        typed: false,
        commands: autocomplete::Commands::load(std::env::var_os("PATH")),
        ctrl_end: None,
        leave_console: false,
        console_rows: 0,
        folders,
        viewed,
        clipboard: Clipboard::default(),
        shell,
        quit: false,
        arc_copies: Vec::new(),
        masks: db.last(Kind::Mask).unwrap_or_else(|| "*".into()),
        assoc: Associations::default(),
        find_mask: db.last(Kind::FindMask).unwrap_or_else(|| "*".into()),
        find_text: db.last(Kind::FindText).unwrap_or_default(),
        db,
    };
    app.apply_highlighting()?;
    app.load_associations()?;
    app.main_loop()
}

/// `far --keys`: prints each key as the program receives it, to find out which
/// combinations a terminal delivers.
pub fn show_keys() -> io::Result<()> {
    let enhanced = terminal::supports_keyboard_enhancement().unwrap_or(false);
    screen::install_signal_restore();
    terminal::enable_raw_mode()?;
    let mut out = io::stdout();
    if enhanced {
        execute!(
            out,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )?;
    }
    let win32 = !enhanced && input::try_enable();
    if win32 {
        execute!(out, Print(input::ENABLE))?;
    }
    // Without this a terminal types a paste out as keys.
    execute!(out, event::EnableBracketedPaste)?;
    let protocol = if enhanced { "yes" } else { "no" };
    let modifiers = if win32 { "yes" } else { "no" };
    execute!(
        out,
        Print(format!(
            "Keyboard protocol: {protocol}. Windows Terminal input mode: {modifiers}. Press keys; Ctrl+C quits.\r\n"
        ))
    )?;
    let mut reader = input::Reader::new();
    let mut next = || -> io::Result<Option<Input>> {
        if win32 {
            return reader.read(Duration::from_millis(500));
        }
        Ok(match event::read()? {
            Event::Key(raw) if raw.kind != KeyEventKind::Release => Some(Input::Key(
                screen::normalize_key(raw.code, raw.modifiers, enhanced),
            )),
            Event::Paste(text) => Some(Input::Paste(text)),
            _ => None,
        })
    };
    let result = (|| -> io::Result<()> {
        loop {
            match next()? {
                Some(Input::Key(key)) => {
                    execute!(out, Print(format!("{:?} {}\r\n", key.code, key.mods)))?;
                    if key.mods == CTRL && key.code == KeyCode::Char('c') {
                        return Ok(());
                    }
                }
                Some(Input::Held(mods)) => {
                    execute!(out, Print(format!("Held: {mods}\r\n")))?;
                }
                Some(Input::Paste(text)) => {
                    // Debug format, so that control characters show as text.
                    execute!(out, Print(format!("Paste: {text:?}\r\n")))?;
                }
                _ => {}
            }
        }
    })();
    execute!(out, event::DisableBracketedPaste)?;
    if win32 {
        execute!(out, Print(input::DISABLE))?;
    }
    if enhanced {
        execute!(out, PopKeyboardEnhancementFlags)?;
    }
    terminal::disable_raw_mode()?;
    result
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

impl App {
    fn main_loop(&mut self) -> io::Result<()> {
        match self.run_keys() {
            Ok(()) => self.settle_arc_copies(true),
            Err(e) => {
                // No dialogs now; keep whatever might hold changes.
                for copy in std::mem::take(&mut self.arc_copies) {
                    if copy.unsaved || file_stamp(&copy.path) != copy.stamp {
                        let dir = copy.scratch.keep();
                        eprintln!("far: changes kept in {}", dir.display());
                    }
                }
                Err(e)
            }
        }
    }

    fn run_keys(&mut self) -> io::Result<()> {
        while !self.quit {
            self.tui.sync_held();
            self.draw_main();
            self.tui.draw()?;
            match self.tui.read(TICK)? {
                Some(Input::Key(key)) => {
                    let before = self.cmd.text();
                    self.on_key(key)?;
                    self.after_cmd_key(&before);
                    self.settle_arc_copies(false)?;
                }
                Some(Input::Paste(text)) => {
                    self.cmd.insert_str(&text);
                    self.refresh_suggest();
                }
                Some(Input::Resize | Input::Held(_)) => {}
                None => self.refresh_changed(),
            }
        }
        Ok(())
    }

    /// True when a panel shows the archive `file`, also as the outer archive
    /// of a nested one.
    fn archive_shown(&self, file: &Path) -> bool {
        self.panels.iter().any(|panel| {
            let mut view = panel.archive.as_ref();
            while let Some(v) = view {
                if v.file == file {
                    return true;
                }
                view = v.outer.as_ref().map(|o| &o.view);
            }
            false
        })
    }

    /// Offers the changed copies whose archive is no longer shown back to
    /// it, and when far quits (`all`) does so for every copy and removes
    /// them. A copy holding changes that could not be put back is kept on
    /// disk, and far says where.
    fn settle_arc_copies(&mut self, all: bool) -> io::Result<()> {
        for index in 0..self.arc_copies.len() {
            let copy = &self.arc_copies[index];
            if !all && self.archive_shown(&copy.file) {
                continue;
            }
            let now = file_stamp(&copy.path);
            if now == copy.stamp {
                continue;
            }
            self.arc_copies[index].stamp = now;
            let copy = &self.arc_copies[index];
            if let Some(reason) = copy.read_only {
                let name = copy.path.file_name().unwrap_or_default().to_string_lossy();
                let archive = copy.file.file_name().unwrap_or_default().to_string_lossy();
                let text = format!(
                    "{name} changed, but {archive} cannot be changed.\n{reason}\n\
                     The changed file is kept when far quits."
                );
                self.arc_copies[index].unsaved = true;
                self.draw_main();
                dialog::alert(&mut self.tui, "Archive", &text)?;
                continue;
            }
            let (file, format, folder, path) = (
                copy.file.clone(),
                copy.format,
                copy.folder.clone(),
                copy.path.clone(),
            );
            let newer = file_stamp(&file) != copy.archive_stamp;
            let result = self.offer_back(&file, format, &folder, &path, newer)?;
            let copy = &mut self.arc_copies[index];
            copy.unsaved = result == OfferBack::Failed;
            if result == OfferBack::Updated {
                copy.archive_stamp = file_stamp(&file);
            }
        }
        if !all {
            return Ok(());
        }
        let mut kept = Vec::new();
        for copy in std::mem::take(&mut self.arc_copies) {
            if copy.unsaved {
                copy.scratch.keep();
                kept.push(copy.path.display().to_string());
            }
        }
        if !kept.is_empty() {
            let mut lines = vec!["Changes that are not in their archive are kept in:".to_string()];
            lines.extend(kept);
            self.draw_main();
            dialog::message(&mut self.tui, "Archive", &lines, &["OK"], true)?;
        }
        Ok(())
    }

    /// Asks whether to put the changed file `path` back into `folder` of the
    /// archive `file`, and does so. `newer` warns that the archive changed
    /// since the file was unpacked, so its copy of the entry may be newer.
    fn offer_back(
        &mut self,
        file: &Path,
        format: Format,
        folder: &str,
        path: &Path,
        newer: bool,
    ) -> io::Result<OfferBack> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let archive = file.file_name().unwrap_or_default().to_string_lossy();
        let mut lines = vec![format!("{name} from {archive} changed.")];
        if newer {
            lines.push(format!("{archive} also changed after it was unpacked,"));
            lines.push("and updating replaces its copy of the file.".to_string());
        }
        lines.push("Update it in the archive?".to_string());
        self.draw_main();
        let answer = dialog::message(
            &mut self.tui,
            "Archive",
            &lines,
            &["Update", "Discard"],
            newer,
        )?;
        if answer != Some(0) {
            return Ok(OfferBack::Discarded);
        }
        let (file, folder, path) = (file.to_path_buf(), folder.to_string(), path.to_path_buf());
        let summary = self.run_op("Update archive", move |ui| {
            archive::update_file(&file, format, &folder, &path, ui)
        })?;
        // Only reload: the selection belongs to whatever the user is doing.
        self.reload_all();
        Ok(if summary.cancelled || summary.skipped > 0 {
            OfferBack::Failed
        } else {
            OfferBack::Updated
        })
    }

    fn panel(&mut self) -> &mut Panel {
        &mut self.panels[self.active]
    }

    fn refresh_changed(&mut self) {
        for panel in &mut self.panels {
            if panel.changed_on_disk() {
                panel.reload();
            }
        }
    }

    fn reload_all(&mut self) {
        for panel in &mut self.panels {
            panel.reload();
        }
    }

    fn draw_main(&mut self) {
        let (w, h) = (self.tui.screen.w, self.tui.screen.h);
        let s = &mut self.tui.screen;
        s.fill(0, 0, w, h, ' ', theme::BLANK);
        s.cursor = None;
        let height = h.saturating_sub(1 + u16::from(self.keybar));
        let half = w / 2;
        let inactive = 1 - self.active;
        for side in 0..2 {
            let (x, width) = if side == 0 {
                (0, half)
            } else {
                (half, w - half)
            };
            if !self.panels[side].visible {
                continue;
            }
            if side == inactive && self.overlay != Overlay::None {
                let source = &self.panels[self.active];
                match self.overlay {
                    Overlay::Info => draw_info(s, source, x, width, height),
                    _ => draw_quick_view(s, source, x, width, height),
                }
            } else {
                self.panels[side].draw(s, x, 0, width, height, side == self.active);
            }
        }
        // Command line.
        let y = height;
        let prompt = format!(
            "{}$ ",
            fit_left(
                &util::tilde(&self.panels[self.active].path),
                (w / 2) as usize
            )
        );
        let x = s.put(0, y, &prompt, theme::CMDLINE);
        let room = (w - x) as usize;
        let (shown, column) = dialog::visible_text(&self.cmd, room.max(1));
        s.put(x, y, &fit(&shown, room), theme::CMDLINE);
        s.cursor = Some((x + column as u16, y));
        if let Some(list) = &self.suggest {
            list.draw(s, x, y);
        }
        if self.keybar && h > 1 {
            s.keybar(h - 1, &PANEL_KEYS);
        }
        // Quick search box under the active panel.
        if let Some(text) = &self.quick {
            let (x, width) = if self.active == 0 {
                (0, half)
            } else {
                (half, w - half)
            };
            let box_w = width.saturating_sub(4).clamp(10, 30);
            let bx = x + (width.saturating_sub(box_w)) / 2;
            let by = height.saturating_sub(3);
            s.frame(bx, by, box_w, 3, false, theme::DIALOG);
            s.title(bx, by, box_w, "Search", theme::DIALOG);
            let inner = box_w as usize - 2;
            s.put(
                bx + 1,
                by + 1,
                &fit(&fit_left(text, inner.saturating_sub(1)), inner),
                theme::INPUT,
            );
            let shown = str_width(text).min(inner - 1) as u16;
            s.cursor = Some((bx + 1 + shown, by + 1));
        }
    }

    fn on_key(&mut self, key: Key) -> io::Result<()> {
        if self.handle_quick(key)? {
            return Ok(());
        }
        if self.suggest_key(key) {
            return Ok(());
        }
        let cmd_empty = self.cmd.is_empty();
        match (key.mods, key.code) {
            (ALT, KeyCode::Char(c)) if c.is_alphanumeric() || c == '.' || c == '_' => {
                let mut text = String::new();
                text.push(c);
                self.quick = Some(String::new());
                self.quick_extend(&text);
            }
            (NONE, KeyCode::Tab) => self.switch_panel(),
            (NONE, KeyCode::Enter) => {
                if cmd_empty {
                    self.open_current()?;
                } else {
                    let text = self.cmd.text();
                    self.cmd.clear();
                    self.execute(&text)?;
                }
            }
            (SHIFT, KeyCode::Enter) => {
                if !cmd_empty {
                    let text = self.cmd.text();
                    self.cmd.clear();
                    self.execute(&text)?;
                } else {
                    self.open_outside()?;
                }
            }
            (CTRL, KeyCode::Enter) => {
                if let Some(entry) = self.panels[self.active].current() {
                    if !entry.is_up {
                        let name = format!("{} ", shell_quote(&entry.name));
                        self.cmd.insert_str(&name);
                    }
                }
            }
            (CTRL, KeyCode::Char('f')) => {
                if let Some(path) = self.panels[self.active].current_path() {
                    let text = format!("{} ", shell_quote(&path.display().to_string()));
                    self.cmd.insert_str(&text);
                }
            }
            (CTRL, KeyCode::Char('[')) | (CTRL, KeyCode::Char(']')) => {
                let side = usize::from(key.code == KeyCode::Char(']'));
                let text = format!(
                    "{} ",
                    shell_quote(&self.panels[side].path.display().to_string())
                );
                self.cmd.insert_str(&text);
            }
            (NONE, KeyCode::Esc) | (CTRL, KeyCode::Char('c')) => self.cmd.clear(),
            (CTRL, KeyCode::Char('e')) => self.history_step(-1),
            (CTRL, KeyCode::Char('x')) => self.history_step(1),
            (NONE, KeyCode::Up) => self.panel().move_by(-1),
            (NONE, KeyCode::Down) => self.panel().move_by(1),
            (NONE, KeyCode::Left) if cmd_empty => self.move_column(-1),
            (NONE, KeyCode::Right) if cmd_empty => self.move_column(1),
            (NONE, KeyCode::Home) if cmd_empty => self.panel().cursor = 0,
            (NONE, KeyCode::End) if cmd_empty => {
                let last = self.panels[self.active].entries.len().saturating_sub(1);
                self.panel().cursor = last;
            }
            (NONE, KeyCode::PageUp) => {
                let page = self.panels[self.active].capacity() as isize;
                self.panel().move_by(-page);
            }
            (NONE, KeyCode::PageDown) => {
                let page = self.panels[self.active].capacity() as isize;
                self.panel().move_by(page);
            }
            (CTRL, KeyCode::PageUp) => self.go_up(),
            (CTRL, KeyCode::PageDown) => self.enter_folder(true)?,
            (CTRL, KeyCode::Char('\\')) => {
                self.navigate(Path::new("/"), None)?;
            }
            (NONE, KeyCode::Insert) => {
                self.panel().toggle_current();
                self.panel().move_by(1);
            }
            (SHIFT, KeyCode::Up) => self.panel().select_move(-1),
            (SHIFT, KeyCode::Down) => self.panel().select_move(1),
            (SHIFT, KeyCode::Left) => {
                let rows = self.panels[self.active].rows as isize;
                self.panel().select_move(-rows);
            }
            (SHIFT, KeyCode::Right) => {
                let rows = self.panels[self.active].rows as isize;
                self.panel().select_move(rows);
            }
            (SHIFT, KeyCode::Home) => self.panel().select_move(isize::MIN / 2),
            (SHIFT, KeyCode::End) => self.panel().select_move(isize::MAX / 2),
            (SHIFT, KeyCode::PageUp) => {
                let page = self.panels[self.active].capacity() as isize;
                self.panel().select_move(-page);
            }
            (SHIFT, KeyCode::PageDown) => {
                let page = self.panels[self.active].capacity() as isize;
                self.panel().select_move(page);
            }
            (NONE, KeyCode::Char('+')) if cmd_empty => self.perform(Action::SelectGroup)?,
            (NONE, KeyCode::Char('-')) if cmd_empty => self.perform(Action::UnselectGroup)?,
            (NONE, KeyCode::Char('*')) if cmd_empty => self.perform(Action::InvertSelection)?,
            (NONE, KeyCode::Char(' ')) if cmd_empty => {}
            (CTRL, KeyCode::Char(' ')) => self.refresh_suggest(),
            (CTRL, KeyCode::End) if !cmd_empty => self.complete_from_history(),
            (NONE, KeyCode::F(9)) => self.top_menu()?,
            (NONE, KeyCode::Delete) if cmd_empty => self.perform(Action::Trash)?,
            (SHIFT, KeyCode::Delete) => self.perform(Action::DeletePermanently)?,
            (CTRL, KeyCode::Insert) => self.copy_names(false),
            (ALT, KeyCode::Insert) => self.copy_names(true),
            _ => {
                if let Some(action) = key_action(key, self.tui.enhanced) {
                    self.perform(action)?;
                } else {
                    self.typed = self.cmd.handle(key.code, key.mods);
                }
            }
        }
        Ok(())
    }

    /// Handles a key while quick search is open. Returns true if consumed.
    fn handle_quick(&mut self, key: Key) -> io::Result<bool> {
        if self.quick.is_none() {
            return Ok(false);
        }
        match (key.mods, key.code) {
            (NONE, KeyCode::Char(c)) | (ALT, KeyCode::Char(c)) => {
                self.quick_extend(&c.to_string());
                Ok(true)
            }
            (NONE, KeyCode::Backspace) => {
                if let Some(text) = &mut self.quick {
                    text.pop();
                }
                Ok(true)
            }
            (CTRL, KeyCode::Enter) => {
                let text = self.quick.clone().unwrap_or_default();
                let from = self.panels[self.active].cursor + 1;
                let panel = &mut self.panels[self.active];
                if let Some(i) = panel.find_prefix(&text, from) {
                    panel.cursor = i;
                }
                Ok(true)
            }
            (NONE, KeyCode::Esc) => {
                self.quick = None;
                Ok(true)
            }
            _ => {
                self.quick = None;
                Ok(false)
            }
        }
    }

    /// Adds to the search text if some name still matches.
    fn quick_extend(&mut self, more: &str) {
        let candidate = format!("{}{more}", self.quick.as_deref().unwrap_or(""));
        let panel = &mut self.panels[self.active];
        if let Some(i) = panel.find_prefix(&candidate, panel.cursor) {
            panel.cursor = i;
            self.quick = Some(candidate);
        }
    }

    fn switch_panel(&mut self) {
        let other = 1 - self.active;
        if !self.panels[other].visible {
            self.panels[other].visible = true;
        }
        self.active = other;
    }

    fn move_column(&mut self, dir: isize) {
        let panel = self.panel();
        let step = if panel.columns > 1 {
            panel.rows as isize
        } else {
            1
        };
        panel.move_by(dir * step);
    }

    fn go_up(&mut self) {
        let panel = &mut self.panels[self.active];
        if let Err(text) = panel.go_up() {
            let _ = dialog::alert(&mut self.tui, "Error", &text);
        } else {
            let path = self.panels[self.active].path.clone();
            self.remember_folder(path);
        }
    }

    /// Ctrl+PgDn: enters a folder or an archive. With `use_assoc`, a file with
    /// an association for Ctrl+PgDn runs its command instead, as in Far, and
    /// Ctrl+Shift+PgDn passes false to always open the archive.
    fn enter_folder(&mut self, use_assoc: bool) -> io::Result<()> {
        let Some(entry) = self.panels[self.active].current().cloned() else {
            return Ok(());
        };
        if entry.is_up {
            self.go_up();
        } else if self.panels[self.active].archive.is_some() {
            if entry.is_dir {
                self.panel().enter_archive_folder(&entry.name);
            } else if use_assoc && self.run_association(Slot::CtrlPgDn)? {
            } else if let Some(format) = archive::detect_any(Path::new(&entry.raw)) {
                let _ = self.enter_nested_archive(format);
            }
        } else if entry.is_dir {
            let path = self.panels[self.active].entry_path(&entry);
            let _ = self.navigate(&path, None);
        } else if use_assoc && self.run_association(Slot::CtrlPgDn)? {
        } else {
            let path = self.panels[self.active].entry_path(&entry);
            if let Some(format) = archive::detect_any(&path) {
                let _ = self.enter_archive(&path, format);
            } else if let Some(format) = archive::detect_volumes(&path) {
                let _ = self.enter_split_archive(&path, format);
            }
        }
        Ok(())
    }

    /// Opens an archive in the active panel.
    fn enter_archive(&mut self, path: &Path, format: Format) -> io::Result<()> {
        if !format.is_available() {
            let text = format!(
                "{} is needed to open this archive",
                format.tool().unwrap_or_default()
            );
            return dialog::alert(&mut self.tui, "Archive", &text);
        }
        self.show_wait("Archive", "Reading the archive...")?;
        if let Err(text) = self.panel().open_archive(path, format) {
            dialog::alert(&mut self.tui, "Archive", &text)?;
        }
        Ok(())
    }

    /// Opens a split archive from its first volume, `name.zip.001`: the volumes
    /// are joined into a scratch copy, which is read-only.
    fn enter_split_archive(&mut self, first: &Path, format: Format) -> io::Result<()> {
        if !format.is_available() {
            let text = format!(
                "{} is needed to open this archive",
                format.tool().unwrap_or_default()
            );
            return dialog::alert(&mut self.tui, "Archive", &text);
        }
        let (tx, rx) = mpsc::channel();
        let from = first.to_path_buf();
        let summary = self.run_op("Join volumes", move |ui| {
            match archive::join_if_split(&from, &|| ui.cancelled()) {
                Ok(joined) => {
                    let _ = tx.send(joined);
                    OpSummary::default()
                }
                Err(e) => {
                    if e.kind() != io::ErrorKind::Interrupted {
                        ui.error(&from, &e.to_string());
                    }
                    OpSummary {
                        skipped: 1,
                        cancelled: e.kind() == io::ErrorKind::Interrupted,
                        ..Default::default()
                    }
                }
            }
        })?;
        let Ok(Some((scratch, path))) = rx.try_recv() else {
            return Ok(());
        };
        if summary.cancelled {
            return Ok(());
        }
        self.show_wait("Archive", "Reading the archive...")?;
        if let Err(text) = self.panel().open_joined(&path, format, first, scratch) {
            dialog::alert(&mut self.tui, "Archive", &text)?;
        }
        Ok(())
    }

    /// Opens the archive under the cursor of the open archive, from a scratch
    /// copy made by the usual safe extraction. It is read-only.
    fn enter_nested_archive(&mut self, format: Format) -> io::Result<()> {
        if !format.is_available() {
            let text = format!(
                "{} is needed to open this archive",
                format.tool().unwrap_or_default()
            );
            return dialog::alert(&mut self.tui, "Archive", &text);
        }
        let inner = {
            let panel = &self.panels[self.active];
            let (Some(view), Some(entry)) = (&panel.archive, panel.current()) else {
                return Ok(());
            };
            archive::join_inner(&view.folder, &entry.name)
        };
        let Some((scratch, path)) = self.extract_current_to_scratch()? else {
            return Ok(());
        };
        self.show_wait("Archive", "Reading the archive...")?;
        if let Err(text) = self.panel().open_nested(&path, format, &inner, scratch) {
            dialog::alert(&mut self.tui, "Archive", &text)?;
        }
        Ok(())
    }

    /// True, after telling the user, when the active panel shows an archive
    /// inside another one, which cannot be changed.
    fn refuse_nested(&mut self, panel: usize, title: &str) -> io::Result<bool> {
        let reason = self.panels[panel]
            .archive
            .as_ref()
            .and_then(|v| v.read_only());
        if let Some(reason) = reason {
            dialog::alert(&mut self.tui, title, reason)?;
        }
        Ok(reason.is_some())
    }

    /// Shows a message while the program does something short.
    fn show_wait(&mut self, title: &str, text: &str) -> io::Result<()> {
        self.draw_main();
        let lines = vec![text.to_string()];
        dialog::draw_message(&mut self.tui.screen, title, &lines, &[], 0, false);
        self.tui.draw()
    }

    fn navigate(&mut self, path: &Path, focus: Option<&OsString>) -> io::Result<()> {
        self.navigate_side(self.active, path, focus)
    }

    fn navigate_side(
        &mut self,
        side: usize,
        path: &Path,
        focus: Option<&OsString>,
    ) -> io::Result<()> {
        match self.panels[side].chdir(path, focus) {
            Ok(()) => self.remember_folder(path.to_path_buf()),
            Err(text) => dialog::alert(&mut self.tui, "Error", &text)?,
        }
        Ok(())
    }

    fn remember_folder(&mut self, path: PathBuf) {
        if let Some(text) = path.to_str() {
            self.db.add(Kind::Folder, text);
        }
        self.folders.retain(|p| p != &path);
        self.folders.push(path);
        if self.folders.len() > HISTORY_LIMIT {
            self.folders.remove(0);
        }
    }

    fn remember_viewed(&mut self, path: &Path, edited: bool) {
        if let Some(text) = path.to_str() {
            let tag = if edited { "e" } else { "v" };
            self.db.add(Kind::View, &format!("{tag}:{text}"));
        }
        self.viewed.retain(|(p, e)| !(p == path && *e == edited));
        self.viewed.push((path.to_path_buf(), edited));
        if self.viewed.len() > HISTORY_LIMIT {
            self.viewed.remove(0);
        }
    }

    fn open_current(&mut self) -> io::Result<()> {
        let Some(entry) = self.panels[self.active].current().cloned() else {
            return Ok(());
        };
        if entry.is_up {
            self.go_up();
        } else if self.panels[self.active].archive.is_some() {
            if entry.is_dir {
                self.panel().enter_archive_folder(&entry.name);
            } else if self.run_association(Slot::Enter)? {
            } else if let Some(format) = archive::detect(Path::new(&entry.raw)) {
                self.enter_nested_archive(format)?;
            } else {
                self.view_in_archive()?;
            }
        } else if entry.is_dir {
            let path = self.panels[self.active].entry_path(&entry);
            self.navigate(&path, None)?;
        } else if self.run_association(Slot::Enter)? {
        } else if let Some(format) = archive::detect(Path::new(&entry.raw)) {
            let path = self.panels[self.active].entry_path(&entry);
            self.enter_archive(&path, format)?;
        } else if let Some(format) = archive::detect_volumes(Path::new(&entry.raw)) {
            let path = self.panels[self.active].entry_path(&entry);
            self.enter_split_archive(&path, format)?;
        } else {
            // Programs and scripts run; any other file opens in the
            // application registered for its type, as Far opens it.
            let path = self.panels[self.active].entry_path(&entry);
            if entry.exec && shell::runs_directly(&path) {
                self.execute(&format!("./{}", shell_quote(&entry.name)))?;
            } else if !self.open_with_application(&path)? {
                self.view_file(&path)?;
            }
        }
        Ok(())
    }

    /// Opens `path` in the application registered for its type. False when
    /// there is no way to, so the caller can fall back to the viewer.
    fn open_with_application(&mut self, path: &Path) -> io::Result<bool> {
        let path_var = std::env::var_os("PATH");
        let Some(command) = shell::opener(path, path_var.as_deref()) else {
            return Ok(false);
        };
        if let Err(e) = shell::launch(command) {
            let text = format!("Cannot open {}: {e}", path.display());
            dialog::alert(&mut self.tui, "Error", &text)?;
        }
        Ok(true)
    }

    /// Shift+Enter: opens the file, or the folder, in the desktop's own
    /// application, as Far opens a folder in Explorer.
    fn open_outside(&mut self) -> io::Result<()> {
        let Some(entry) = self.panels[self.active].current().cloned() else {
            return Ok(());
        };
        if self.panels[self.active].archive.is_some() {
            return Ok(());
        }
        let path = if entry.is_up {
            self.panels[self.active].path.clone()
        } else {
            self.panels[self.active].entry_path(&entry)
        };
        if !self.open_with_application(&path)? {
            let text = "No application to open it with: install wslu or xdg-utils";
            dialog::alert(&mut self.tui, "Open", text)?;
        }
        Ok(())
    }

    fn history_step(&mut self, dir: isize) {
        if self.history.is_empty() {
            return;
        }
        let last = self.history.len() as isize - 1;
        let next = match self.history_pos {
            None if dir < 0 => last,
            None => return,
            Some(i) => i as isize + dir,
        };
        if next > last {
            self.history_pos = None;
            self.cmd.clear();
        } else {
            let i = next.max(0) as usize;
            self.history_pos = Some(i);
            let text = self.history[i].clone();
            self.cmd.set(&text);
        }
    }

    fn remember_command(&mut self, command: &str) {
        self.history_pos = None;
        self.db.add(Kind::Command, command);
        self.history.retain(|c| c != command);
        self.history.push(command.to_string());
        if self.history.len() > HISTORY_LIMIT {
            self.history.remove(0);
        }
    }

    /// Runs a command on the console, then returns to the panels.
    fn execute(&mut self, command: &str) -> io::Result<()> {
        self.execute_with(command, true)
    }

    /// Runs a command on the console, adding it to the history if `remember`.
    fn execute_with(&mut self, command: &str, remember: bool) -> io::Result<()> {
        if is_exit_command(command) {
            self.quit = true;
            return Ok(());
        }
        if is_about_command(command) {
            dialog::message(
                &mut self.tui,
                "Version information",
                &about_lines(),
                &["OK"],
                false,
            )?;
            return Ok(());
        }
        self.tui.show_console()?;
        let result = self.run_on_console(command, remember);
        self.tui.enter()?;
        result
    }

    /// Prints and runs a command. The console must already be showing.
    fn run_on_console(&mut self, command: &str, remember: bool) -> io::Result<()> {
        if remember {
            self.remember_command(command);
        }
        let cwd = self.panels[self.active].path.clone();
        let mut out = io::stdout();
        terminal::disable_raw_mode()?;
        execute!(
            out,
            Print(format!(
                "{}$ {}\r\n",
                util::printable(&util::tilde(&cwd)),
                util::printable(command)
            )),
            cursor::Show
        )?;
        let finished = self.shell.run(command, &cwd);
        terminal::enable_raw_mode()?;
        match finished {
            Ok(done) => {
                if let Some(path) = done.cwd {
                    if path != cwd && path.is_dir() {
                        let _ = self.panels[self.active].chdir(&path, None);
                        self.remember_folder(path);
                    }
                }
            }
            Err(e) => {
                execute!(out, Print(format!("far: cannot start bash: {e}\r\n")))?;
            }
        }
        self.reload_all();
        Ok(())
    }

    /// Ctrl+O: the real terminal screen, with its output and scrollback.
    fn console(&mut self) -> io::Result<()> {
        self.tui.show_console()?;
        let result = self.console_loop();
        self.tui.enter()?;
        result
    }

    fn console_loop(&mut self) -> io::Result<()> {
        let mut out = io::stdout();
        loop {
            let (w, _) = terminal::size()?;
            let prompt = format!(
                "{}$ ",
                util::printable(&util::tilde(&self.panels[self.active].path))
            );
            let prompt = fit_left(&prompt, (w / 2) as usize);
            let room = (w as usize).saturating_sub(str_width(&prompt)).max(1);
            let (shown, column) = dialog::visible_text(&self.cmd, room);
            execute!(
                out,
                Print("\r"),
                terminal::Clear(terminal::ClearType::CurrentLine),
                Print(&prompt),
                Print(fit(&shown, room).trim_end())
            )?;
            self.print_suggest(str_width(&prompt))?;
            execute!(
                out,
                cursor::MoveToColumn((str_width(&prompt) + column) as u16)
            )?;
            let Some(input) = self.tui.read(TICK)? else {
                continue;
            };
            let key = match input {
                Input::Key(key) => key,
                Input::Paste(text) => {
                    self.cmd.insert_str(&text);
                    self.refresh_suggest();
                    continue;
                }
                Input::Resize | Input::Held(_) => continue,
            };
            let before = self.cmd.text();
            self.typed = false;
            if !self.suggest_key(key) {
                self.console_key(key)?;
            }
            self.after_cmd_key(&before);
            if self.quit || self.leave_console {
                self.leave_console = false;
                return Ok(());
            }
        }
    }

    /// A key on the console that the AutoComplete list did not take.
    fn console_key(&mut self, key: Key) -> io::Result<()> {
        let mut out = io::stdout();
        let (w, _) = terminal::size()?;
        let prompt = format!(
            "{}$ ",
            util::printable(&util::tilde(&self.panels[self.active].path))
        );
        let prompt = fit_left(&prompt, (w / 2) as usize);
        {
            match (key.mods, key.code) {
                (CTRL, KeyCode::Char('o')) => {
                    self.close_console_suggest()?;
                    execute!(
                        out,
                        Print("\r"),
                        terminal::Clear(terminal::ClearType::CurrentLine)
                    )?;
                    self.leave_console = true;
                    return Ok(());
                }
                (NONE, KeyCode::Enter) | (SHIFT, KeyCode::Enter) => {
                    self.close_console_suggest()?;
                    let text = self.cmd.text();
                    self.cmd.clear();
                    execute!(
                        out,
                        Print("\r"),
                        terminal::Clear(terminal::ClearType::CurrentLine)
                    )?;
                    if text.trim().is_empty() {
                        execute!(out, Print(format!("{prompt}\r\n")))?;
                    } else if is_exit_command(&text) {
                        self.quit = true;
                        return Ok(());
                    } else if is_about_command(&text) {
                        let lines = about_lines().join("\r\n");
                        execute!(out, Print(format!("{prompt}{text}\r\n{lines}\r\n")))?;
                    } else {
                        self.run_on_console(&text, true)?;
                    }
                }
                (NONE, KeyCode::Tab) => self.complete_command()?,
                // As in a shell: give up on this line and start another.
                (CTRL, KeyCode::Char('c')) => {
                    self.close_console_suggest()?;
                    self.cmd.clear();
                    execute!(out, Print("^C\r\n"))?;
                }
                (NONE, KeyCode::Esc) => self.cmd.clear(),
                (NONE, KeyCode::Up) | (CTRL, KeyCode::Char('e')) => self.history_step(-1),
                (NONE, KeyCode::Down) | (CTRL, KeyCode::Char('x')) => self.history_step(1),
                (CTRL, KeyCode::Char(' ')) => self.refresh_suggest(),
                (CTRL, KeyCode::End) if !self.cmd.is_empty() => self.complete_from_history(),
                _ => {
                    self.typed = self.cmd.handle(key.code, key.mods);
                }
            }
        }
        Ok(())
    }

    /// Keys for the open AutoComplete list. Returns true when the key was used.
    fn suggest_key(&mut self, key: Key) -> bool {
        let Some(list) = &mut self.suggest else {
            return false;
        };
        match list.key(key) {
            autocomplete::Outcome::Ignored => return false,
            autocomplete::Outcome::Moved => {}
            autocomplete::Outcome::Close => self.suggest = None,
            autocomplete::Outcome::Pick(text) => {
                self.cmd.set(&text);
                self.suggest = None;
            }
            autocomplete::Outcome::Remove(text) => {
                self.db.remove(Kind::Command, &text);
                self.history.retain(|c| c != &text);
                self.history_pos = None;
                let chosen = list.chosen;
                self.refresh_suggest();
                if let Some(list) = &mut self.suggest {
                    let last = list.items.len() - 1;
                    list.chosen = chosen.map(|c| c.min(last));
                }
            }
        }
        true
    }

    /// After a key: typing opens or updates the list, and any other change of
    /// the text, such as a history step, closes it.
    fn after_cmd_key(&mut self, before: &str) {
        let typed = std::mem::take(&mut self.typed);
        if self.cmd.text() == before {
            return;
        }
        if typed {
            self.refresh_suggest();
        } else {
            self.suggest = None;
        }
    }

    /// Fills the AutoComplete list for the command line as it now is.
    fn refresh_suggest(&mut self) {
        let history: Vec<String> = self.history.iter().rev().cloned().collect();
        let env: Vec<String> = std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .collect();
        let sources = autocomplete::Sources {
            history: &history,
            cwd: &self.panels[self.active].path,
            commands: self.commands.get(),
            env: &env,
        };
        let items = autocomplete::suggestions(&self.cmd.text(), &sources);
        self.suggest = autocomplete::List::new(items);
    }

    /// Ctrl+End at the end of the command line: the newest earlier command that
    /// starts with the typed text, and the next one on each further press.
    fn complete_from_history(&mut self) {
        if self.cmd.cursor() < self.cmd.text().chars().count() {
            self.cmd.handle(KeyCode::End, CTRL);
            return;
        }
        let text = self.cmd.text();
        let (prefix, after) = match &self.ctrl_end {
            Some((prefix, shown)) if *shown == text => (prefix.clone(), Some(text.clone())),
            _ => (text.clone(), None),
        };
        let lower = prefix.to_lowercase();
        let matches: Vec<&String> = self
            .history
            .iter()
            .rev()
            .filter(|c| c.to_lowercase().starts_with(&lower) && **c != prefix)
            .collect();
        let next = match after {
            Some(shown) => matches
                .iter()
                .position(|c| **c == shown)
                .and_then(|i| matches.get(i + 1)),
            None => matches.first(),
        };
        if let Some(next) = next {
            let next = (*next).clone();
            self.cmd.set(&next);
            self.ctrl_end = Some((prefix, next));
        }
    }

    /// Draws the AutoComplete list on the console as a framed box just above
    /// the command line, as Far does. To make room, the command line moves down
    /// with line feeds, so that output scrolls up into the scrollback rather
    /// than being drawn over. When the list shrinks or closes, the command line
    /// moves back up over the rows it no longer needs. The cursor must be at
    /// the end of the command line; it ends there, or on the same row.
    fn print_suggest(&mut self, x: usize) -> io::Result<()> {
        let (w, h) = terminal::size()?;
        let rows = match &self.suggest {
            Some(list) if (w as usize) >= x + 4 => {
                list.shown((h as usize).saturating_sub(3)).len() as u16
            }
            _ => 0,
        };
        let needed = if rows == 0 { 0 } else { rows + 2 };
        let mut out = io::stdout();
        if needed != self.console_rows {
            let line = self.console_line();
            if needed > self.console_rows {
                execute!(
                    out,
                    Print("\r"),
                    terminal::Clear(terminal::ClearType::CurrentLine),
                    Print("\r\n".repeat((needed - self.console_rows) as usize))
                )?;
            } else {
                execute!(
                    out,
                    cursor::MoveUp(self.console_rows - needed),
                    Print("\r"),
                    terminal::Clear(terminal::ClearType::FromCursorDown)
                )?;
            }
            execute!(out, Print(line))?;
            self.console_rows = needed;
        }
        let Some(list) = self.suggest.as_ref().filter(|_| needed > 0) else {
            return Ok(());
        };
        let mut boxed = Screen::new(w, needed);
        list.draw(&mut boxed, x as u16, needed);
        execute!(out, cursor::SavePosition, cursor::MoveUp(needed))?;
        for row in 0..needed {
            execute!(
                out,
                cursor::MoveToColumn(0),
                terminal::Clear(terminal::ClearType::CurrentLine),
                cursor::MoveToColumn(x as u16)
            )?;
            self.tui.print_row(&boxed, row, x as u16)?;
            execute!(out, cursor::MoveDown(1))?;
        }
        execute!(out, cursor::RestorePosition)?;
        Ok(())
    }

    /// Closes the list on the console and takes back the rows of its box.
    fn close_console_suggest(&mut self) -> io::Result<()> {
        self.suggest = None;
        execute!(io::stdout(), cursor::MoveToColumn(0))?;
        self.print_suggest(0)
    }

    /// The console's prompt and command line, as `console_loop` prints them.
    fn console_line(&self) -> String {
        let (w, _) = terminal::size().unwrap_or((80, 24));
        let prompt = format!(
            "{}$ ",
            util::printable(&util::tilde(&self.panels[self.active].path))
        );
        let prompt = fit_left(&prompt, (w / 2) as usize);
        let room = (w as usize).saturating_sub(str_width(&prompt)).max(1);
        let (shown, _) = dialog::visible_text(&self.cmd, room);
        format!("{prompt}{}", fit(&shown, room).trim_end())
    }

    /// Tab on the console. Panels keep Tab for changing panel, as in Far.
    fn complete_command(&mut self) -> io::Result<()> {
        self.close_console_suggest()?;
        let cwd = self.panels[self.active].path.clone();
        let path = std::env::var_os("PATH");
        let done = shell::complete(&self.cmd.before_cursor(), &cwd, path.as_deref());
        if let Some(text) = done.text {
            self.cmd.replace_to_cursor(done.start, &text);
        } else if !done.choices.is_empty() {
            let (w, _) = terminal::size()?;
            let mut out = io::stdout();
            execute!(
                out,
                Print("\r"),
                terminal::Clear(terminal::ClearType::CurrentLine),
                Print(choice_table(&done.choices, w as usize))
            )?;
        }
        Ok(())
    }

    fn copy_names(&mut self, full: bool) {
        let panel = &self.panels[self.active];
        let lines: Vec<String> = panel
            .targets()
            .iter()
            .map(|p| {
                if full {
                    p.display().to_string()
                } else {
                    p.file_name()
                        .map_or(String::new(), |n| n.to_string_lossy().into_owned())
                }
            })
            .collect();
        let text = lines.join("\n");
        if !text.is_empty() {
            self.tui.set_clipboard(&text);
            self.clipboard = Clipboard {
                text,
                vertical: false,
            };
        }
    }

    fn perform(&mut self, action: Action) -> io::Result<()> {
        let inside = self.panels[self.active].archive.is_some();
        if inside
            && matches!(
                action,
                Action::Link | Action::Attributes | Action::CopyHere | Action::RenameHere
            )
        {
            let text = "This command does not work inside an archive";
            return dialog::alert(&mut self.tui, "Archive", text);
        }
        match action {
            Action::DeleteCurrent => self.delete_current()?,
            Action::ArchiveAdd => self.archive_add()?,
            Action::ArchiveExtract => self.archive_extract()?,
            Action::ArchiveCommands => self.archive_commands()?,
            Action::View => self.view_current()?,
            Action::Edit => self.edit_current()?,
            Action::ViewAlt => self.view_or_edit_alt(Slot::AltView)?,
            Action::EditAlt => self.view_or_edit_alt(Slot::AltEdit)?,
            Action::ViewInternal => self.view_current_with(false)?,
            Action::EditInternal => self.edit_current_with(false)?,
            Action::FileAssociations => self.edit_associations()?,
            Action::OpenArchive => self.enter_folder(false)?,
            Action::NewFile => self.new_file()?,
            Action::Copy => self.copy_dialog(false)?,
            Action::CopyHere => self.copy_dialog(true)?,
            Action::Move => self.move_dialog(false)?,
            Action::RenameHere => self.move_dialog(true)?,
            Action::Link => self.link_dialog()?,
            Action::MkDir => self.mkdir_dialog()?,
            Action::Trash => self.delete_dialog(false)?,
            Action::DeletePermanently => self.delete_dialog(true)?,
            Action::Attributes => self.attributes_dialog()?,
            Action::SelectGroup => self.group_dialog(true)?,
            Action::UnselectGroup => self.group_dialog(false)?,
            Action::InvertSelection => self.panel().invert_selection(),
            Action::SelectAll => self.panel().select_mask("*", true),
            Action::ClearSelection => self.panel().clear_selection(),
            Action::FindFiles => self.find_dialog()?,
            Action::CommandHistory => self.command_history()?,
            Action::FolderHistory => self.folder_history()?,
            Action::ViewHistory => self.view_history()?,
            Action::SwapPanels => self.panels.swap(0, 1),
            Action::TogglePanels => {
                let on = !(self.panels[0].visible || self.panels[1].visible);
                self.panels[0].visible = on;
                self.panels[1].visible = on;
            }
            Action::ToggleLeft => self.toggle_side(0),
            Action::ToggleRight => self.toggle_side(1),
            Action::ToggleInactive => self.toggle_side(1 - self.active),
            Action::ToggleHidden => {
                let show = !self.panels[self.active].show_hidden;
                for panel in &mut self.panels {
                    panel.show_hidden = show;
                    panel.reload();
                }
            }
            Action::ToggleKeybar => self.keybar = !self.keybar,
            Action::Console => self.console()?,
            Action::Reread => self.reload_all(),
            Action::Location(side) => self.location_menu(side)?,
            Action::SetView(view) => self.panel().view = view,
            Action::SetSort(sort) => self.panel().set_sort(sort),
            Action::SortMenu => self.sort_menu()?,
            Action::Info => self.toggle_overlay(Overlay::Info),
            Action::QuickView => self.toggle_overlay(Overlay::QuickView),
            Action::Help => self.help()?,
            Action::About => {
                dialog::message(
                    &mut self.tui,
                    "Version information",
                    &about_lines(),
                    &["OK"],
                    false,
                )?;
            }
            Action::Highlighting => self.edit_highlighting()?,
            Action::Quit => {
                let lines = vec!["Do you want to quit?".to_string()];
                if dialog::message(&mut self.tui, "Quit", &lines, &["Yes", "No"], false)? == Some(0)
                {
                    self.quit = true;
                }
            }
        }
        Ok(())
    }

    fn toggle_side(&mut self, side: usize) {
        self.panels[side].visible = !self.panels[side].visible;
        if !self.panels[self.active].visible && self.panels[1 - self.active].visible {
            self.active = 1 - self.active;
        }
    }

    fn toggle_overlay(&mut self, overlay: Overlay) {
        self.overlay = if self.overlay == overlay {
            Overlay::None
        } else {
            overlay
        };
        self.panels[1 - self.active].visible = true;
    }

    fn view_current(&mut self) -> io::Result<()> {
        self.view_current_with(true)
    }

    /// F3, or with `use_assoc` false Ctrl+Shift+F3, which skips associations.
    fn view_current_with(&mut self, use_assoc: bool) -> io::Result<()> {
        let Some(entry) = self.panels[self.active].current().cloned() else {
            return Ok(());
        };
        if self.panels[self.active].archive.is_some() {
            return if entry.is_dir || (use_assoc && self.run_association(Slot::View)?) {
                Ok(())
            } else {
                self.view_in_archive()
            };
        }
        if entry.is_dir {
            return self.count_folders();
        }
        if use_assoc && self.run_association(Slot::View)? {
            return Ok(());
        }
        let path = self.panels[self.active].entry_path(&entry);
        self.view_file(&path)
    }

    fn view_file(&mut self, path: &Path) -> io::Result<()> {
        self.view_file_at(path, 0)
    }

    /// Views `path` with line `start_line`, from 0, at the top.
    fn view_file_at(&mut self, path: &Path, mut start_line: usize) -> io::Result<()> {
        let mut current = path.to_path_buf();
        loop {
            self.remember_viewed(&current, false);
            let db = self.db.clone();
            let exit = viewer::run_at(
                &mut self.tui,
                &current,
                start_line,
                &mut self.keybar,
                &mut self.clipboard,
                &db,
            );
            self.draw_main();
            match exit {
                Ok(ViewerExit::Close) => {}
                Ok(ViewerExit::Edit(line)) => return self.edit_file_at(&current, line),
                Ok(ViewerExit::GoToFile) => return self.jump_to(&current),
                Ok(ViewerExit::History) => return self.view_history(),
                Ok(ViewerExit::NextFile) | Ok(ViewerExit::PreviousFile) => {
                    let forward = matches!(exit, Ok(ViewerExit::NextFile));
                    if let Some(next) = self.adjacent_file(&current, forward) {
                        current = next;
                        start_line = 0;
                        continue;
                    }
                }
                Err(e) => {
                    let text = format!("{}\n{e}", current.display());
                    dialog::alert(&mut self.tui, "Viewer", &text)?;
                }
            }
            self.reload_all();
            return Ok(());
        }
    }

    /// The next or previous file in the active panel, moving its cursor too.
    fn adjacent_file(&mut self, current: &Path, forward: bool) -> Option<PathBuf> {
        let panel = &mut self.panels[self.active];
        let name = current.file_name()?;
        let at = panel.entries.iter().position(|e| e.raw == name)?;
        let found = if forward {
            (at + 1..panel.entries.len()).find(|i| !panel.entries[*i].is_dir)
        } else {
            (0..at).rev().find(|i| !panel.entries[*i].is_dir)
        }?;
        panel.cursor = found;
        Some(panel.entry_path(&panel.entries[found]))
    }

    fn edit_current(&mut self) -> io::Result<()> {
        self.edit_current_with(true)
    }

    /// F4, or with `use_assoc` false Ctrl+Shift+F4, which skips associations.
    fn edit_current_with(&mut self, use_assoc: bool) -> io::Result<()> {
        let Some(entry) = self.panels[self.active].current().cloned() else {
            return Ok(());
        };
        if entry.is_up || entry.is_dir {
            return Ok(());
        }
        if use_assoc && self.run_association(Slot::Edit)? {
            return Ok(());
        }
        if self.panels[self.active].archive.is_some() {
            return self.edit_in_archive();
        }
        let path = self.panels[self.active].entry_path(&entry);
        self.edit_file(&path)
    }

    /// Alt+F3 and Alt+F4: the associated command, else the external viewer or
    /// editor, which on Linux is `$PAGER`, or `$VISUAL` then `$EDITOR`. Without
    /// one, or inside an archive, the internal viewer or editor.
    fn view_or_edit_alt(&mut self, slot: Slot) -> io::Result<()> {
        let view = slot == Slot::AltView;
        let panel = &self.panels[self.active];
        let file = panel
            .current()
            .filter(|e| !e.is_up && !e.is_dir && panel.archive.is_none())
            .map(|e| panel.entry_path(e));
        let Some(path) = file else {
            if self.run_association(slot)? {
                return Ok(());
            }
            return if view {
                self.view_current_with(false)
            } else {
                self.edit_current_with(false)
            };
        };
        if self.run_association(slot)? {
            return Ok(());
        }
        let names: &[&str] = if view {
            &["PAGER"]
        } else {
            &["VISUAL", "EDITOR"]
        };
        let external = names
            .iter()
            .filter_map(|n| std::env::var(n).ok())
            .find(|v| !v.trim().is_empty());
        // A name that is not UTF-8 cannot be put in a command unchanged.
        let text = path.to_str().map(str::to_string);
        match external.zip(text) {
            Some((program, text)) => {
                let command = format!("{program} {}", shell_quote(&text));
                self.execute_with(&command, false)
            }
            None if view => self.view_file(&path),
            None => self.edit_file(&path),
        }
    }

    /// What Far's special symbols refer to now.
    fn meta_context(&self) -> assoc::MetaContext {
        let info = |panel: &Panel| assoc::PanelInfo {
            path: panel.path.clone(),
            current: panel.current().filter(|e| !e.is_up).map(|e| e.raw.clone()),
            selected: panel
                .targets()
                .iter()
                .filter_map(|p| p.file_name().map(|n| n.to_os_string()))
                .collect(),
        };
        assoc::MetaContext {
            active: info(&self.panels[self.active]),
            passive: info(&self.panels[1 - self.active]),
            active_is_left: self.active == 0,
        }
    }

    /// Runs the command that an association gives `slot` for the file under
    /// the cursor, asking which when several match, as Far does. True when an
    /// association took the key, even if the user then cancelled.
    fn run_association(&mut self, slot: Slot) -> io::Result<bool> {
        let panel = &self.panels[self.active];
        let Some(entry) = panel.current().filter(|e| !e.is_up && !e.is_dir) else {
            return Ok(false);
        };
        let name = entry.raw.to_string_lossy().into_owned();
        let found: Vec<assoc::Association> = self
            .assoc
            .matching(&name, slot)
            .into_iter()
            .cloned()
            .collect();
        let chosen = match found.len() {
            0 => return Ok(false),
            1 => found[0].clone(),
            _ => {
                let labels: Vec<String> = found.iter().map(|a| a.label()).collect();
                match dialog::menu(&mut self.tui, "Select association", &labels, 0)? {
                    Some(i) => found[i].clone(),
                    None => return Ok(true),
                }
            }
        };
        let mut ctx = self.meta_context();
        // Inside an archive the command gets an unpacked copy, which is kept
        // until the archive is left, and runs in the copy's folder.
        let view = self.panels[self.active]
            .archive
            .as_ref()
            .map(|v| (v.file.clone(), v.format, v.folder.clone(), v.read_only()));
        let mut copy = None;
        if let Some((file, format, folder, read_only)) = view {
            // As the internal editor, edit commands are refused where the
            // changes could not be put back.
            if matches!(slot, Slot::Edit | Slot::AltEdit)
                && self.refuse_nested(self.active, "Edit")?
            {
                return Ok(true);
            }
            let archive_stamp = file_stamp(&file);
            let Some((scratch, path)) = self.extract_current_to_scratch()? else {
                return Ok(true);
            };
            let name = path.file_name().unwrap_or_default().to_os_string();
            ctx.active = assoc::PanelInfo {
                path: scratch.path().to_path_buf(),
                current: Some(name.clone()),
                selected: vec![name],
            };
            copy = Some(ArcCopy {
                scratch,
                stamp: file_stamp(&path),
                path,
                file,
                format,
                folder,
                archive_stamp,
                read_only,
                unsaved: false,
            });
        }
        let tui = &mut self.tui;
        let mut ask = |title: &str, init: &str| -> Option<String> {
            dialog::prompt(tui, "Execute", title, init).ok().flatten()
        };
        match assoc::expand(chosen.command(slot), &ctx, &mut ask) {
            Err(text) => dialog::alert(&mut self.tui, "File associations", &text)?,
            Ok(None) => {}
            Ok(Some(expanded)) => {
                let special =
                    is_exit_command(&expanded.command) || is_about_command(&expanded.command);
                let command = match &copy {
                    Some(_) if special => expanded.command.clone(),
                    Some(copy) => {
                        let dir = copy.path.parent().unwrap_or(Path::new("/"));
                        let Some(dir) = dir.to_str() else {
                            // Running elsewhere, `!.!` could name a real file.
                            let text = "The temporary folder's name is not UTF-8";
                            dialog::alert(&mut self.tui, "File associations", text)?;
                            return Ok(true);
                        };
                        // A subshell, so the console's folder stays where it
                        // is. The newline ends a trailing `#` comment.
                        format!("( cd {} && {}\n)", shell_quote(dir), expanded.command)
                    }
                    None => expanded.command.clone(),
                };
                self.execute_with(&command, false)?;
                // The list file, if any, is removed only now.
                drop(expanded);
                self.arc_copies.extend(copy);
            }
        }
        Ok(true)
    }

    /// F9, Commands, File associations: Far's list, where `Ins` adds, `F4` or
    /// `Enter` edits, `Del` deletes and `Ctrl+Up`, `Ctrl+Down` move.
    fn edit_associations(&mut self) -> io::Result<()> {
        let Some(path) = assoc::settings_path() else {
            return dialog::alert(&mut self.tui, "File associations", "HOME is not set");
        };
        let keys = [
            Key {
                code: KeyCode::Insert,
                mods: NONE,
            },
            Key {
                code: KeyCode::F(4),
                mods: NONE,
            },
            Key {
                code: KeyCode::Delete,
                mods: NONE,
            },
            Key {
                code: KeyCode::Up,
                mods: CTRL,
            },
            Key {
                code: KeyCode::Down,
                mods: CTRL,
            },
        ];
        let mut focus = 0;
        loop {
            if self.assoc.list.is_empty() {
                // An empty list has nothing to show; start with a new entry.
                if !self.edit_association(&path, None, 0)? {
                    return Ok(());
                }
                continue;
            }
            // Dialogs leave their drawing behind; the list goes over the panels.
            self.draw_main();
            let items: Vec<String> = self.assoc.list.iter().map(|a| a.label()).collect();
            let at = match dialog::menu_keys(
                &mut self.tui,
                "File associations",
                &items,
                focus,
                &keys,
            )? {
                dialog::MenuResult::Closed => return Ok(()),
                dialog::MenuResult::Chosen(i) => {
                    focus = i;
                    self.edit_association(&path, Some(i), i)?;
                    continue;
                }
                dialog::MenuResult::Key(key, i) => {
                    focus = i;
                    key
                }
            };
            let last = self.assoc.list.len() - 1;
            match (at.mods, at.code) {
                (NONE, KeyCode::Insert) => {
                    self.edit_association(&path, None, focus)?;
                }
                (NONE, KeyCode::F(4)) => {
                    self.edit_association(&path, Some(focus), focus)?;
                }
                (NONE, KeyCode::Delete) => {
                    let lines = vec![
                        "Do you wish to delete association for".to_string(),
                        self.assoc.list[focus].label(),
                    ];
                    let answer = dialog::message(
                        &mut self.tui,
                        "File associations",
                        &lines,
                        &["Delete", "Cancel"],
                        true,
                    )?;
                    if answer == Some(0) {
                        self.assoc.list.remove(focus);
                        focus = focus.min(self.assoc.list.len().saturating_sub(1));
                        self.save_associations(&path)?;
                    }
                }
                (CTRL, KeyCode::Up) if focus > 0 => {
                    self.assoc.list.swap(focus, focus - 1);
                    focus -= 1;
                    self.save_associations(&path)?;
                }
                (CTRL, KeyCode::Down) if focus < last => {
                    self.assoc.list.swap(focus, focus + 1);
                    focus += 1;
                    self.save_associations(&path)?;
                }
                _ => {}
            }
        }
    }

    /// Far's "Edit file associations" dialog, for entry `index` or a new one
    /// inserted at `insert_at`. True when it was saved.
    fn edit_association(
        &mut self,
        path: &Path,
        index: Option<usize>,
        insert_at: usize,
    ) -> io::Result<bool> {
        let mut new = index
            .map(|i| self.assoc.list[i].clone())
            .unwrap_or_default();
        // A mistake in the mask reopens the form with what was typed.
        loop {
            let mut fields = vec![
                Field::text("A file &mask or several file masks:", &new.mask),
                Field::text("&Description of the association:", &new.description),
            ];
            for slot in assoc::SLOTS {
                fields.push(Field::text(slot.label(), new.command(slot)));
            }
            let mut form = Form::new(fields);
            if !form.run(&mut self.tui, "Edit file associations")? {
                return Ok(false);
            }
            new.mask = form.text(0).trim().to_string();
            new.description = form.text(1).trim().to_string();
            for (i, slot) in assoc::SLOTS.iter().enumerate() {
                new.set_command(*slot, &form.text(2 + i));
            }
            let problems = self.assoc.mask_problems(&new.mask);
            if problems.is_empty() {
                break;
            }
            self.draw_main();
            let mut lines = vec!["File mask:".to_string()];
            lines.extend(problems);
            dialog::message(&mut self.tui, "File associations", &lines, &["OK"], true)?;
            self.draw_main();
        }
        match index {
            Some(i) => self.assoc.list[i] = new,
            None => {
                let at = insert_at.min(self.assoc.list.len());
                self.assoc.list.insert(at, new);
            }
        }
        self.save_associations(path)?;
        Ok(true)
    }

    fn save_associations(&mut self, path: &Path) -> io::Result<()> {
        self.assoc.recompile();
        if let Err(e) = self.assoc.save(path) {
            let text = format!("{}: {e}", path.display());
            dialog::alert(&mut self.tui, "File associations", &text)?;
        }
        Ok(())
    }

    /// Reads the associations file and reports its mistakes.
    fn load_associations(&mut self) -> io::Result<()> {
        let groups = self.panels[0].highlight.mask_groups.clone();
        self.assoc = assoc::settings_path().map_or_else(Associations::default, |path| {
            Associations::load(&path, &groups)
        });
        let problems = self.assoc.problems.clone();
        if !problems.is_empty() {
            self.draw_main();
            let mut lines = vec!["File associations:".to_string()];
            lines.extend(problems.iter().take(10).cloned());
            if problems.len() > 10 {
                lines.push(format!("…and {} more", problems.len() - 10));
            }
            dialog::message(&mut self.tui, "File associations", &lines, &["OK"], true)?;
        }
        Ok(())
    }

    fn edit_file(&mut self, path: &Path) -> io::Result<()> {
        self.edit_file_at(path, 0)
    }

    /// Edits `path` with line `start_line`, from 0, at the top.
    fn edit_file_at(&mut self, path: &Path, start_line: usize) -> io::Result<()> {
        self.remember_viewed(path, true);
        let name_on = |panel: &Panel| panel.current().filter(|e| !e.is_up).map(|e| e.name.clone());
        let db = self.db.clone();
        let mut ctx = EditorContext {
            clipboard: &mut self.clipboard,
            keybar: &mut self.keybar,
            db: &db,
            active_name: name_on(&self.panels[self.active]),
            passive_name: name_on(&self.panels[1 - self.active]),
            start_line,
        };
        let exit = editor::run(&mut self.tui, path, &mut ctx)?;
        self.reload_all();
        if let Some(name) = path.file_name() {
            if path.parent() == Some(self.panels[self.active].path.as_path()) {
                let name = name.to_os_string();
                self.panel().goto_name(&name);
            }
        }
        self.draw_main();
        match exit {
            EditorExit::Close => Ok(()),
            EditorExit::View(saved, line) => self.view_file_at(&saved, line),
            EditorExit::NewFile => self.new_file(),
            EditorExit::GoToFile => self.jump_to(path),
            EditorExit::History => self.view_history(),
        }
    }

    /// Loads the highlighting groups into both panels and reports any mistakes.
    fn apply_highlighting(&mut self) -> io::Result<()> {
        let loaded = highlight::settings_path()
            .map_or_else(Highlight::default, |path| Highlight::load(&path));
        let problems = loaded.problems.clone();
        let loaded = Rc::new(loaded);
        for panel in &mut self.panels {
            panel.highlight = loaded.clone();
        }
        if !problems.is_empty() {
            self.draw_main();
            let mut lines = vec!["Files highlighting:".to_string()];
            lines.extend(problems.iter().take(10).cloned());
            if problems.len() > 10 {
                lines.push(format!("…and {} more", problems.len() - 10));
            }
            dialog::message(&mut self.tui, "Files highlighting", &lines, &["OK"], true)?;
        }
        Ok(())
    }

    /// Far edits these groups in a dialog. Here they are a text file, which starts
    /// as the defaults, so the editor does the work.
    fn edit_highlighting(&mut self) -> io::Result<()> {
        let Some(path) = highlight::settings_path() else {
            return dialog::alert(&mut self.tui, "Files highlighting", "HOME is not set");
        };
        let created = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| {
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
            })
            .and_then(|mut file| file.write_all(highlight::DEFAULT_TEXT.as_bytes()));
        if let Err(e) = created {
            if e.kind() != io::ErrorKind::AlreadyExists {
                let text = format!("{}: {e}", path.display());
                return dialog::alert(&mut self.tui, "Files highlighting", &text);
            }
        }
        self.edit_file(&path)?;
        self.apply_highlighting()
    }

    fn new_file(&mut self) -> io::Result<()> {
        let Some(name) = dialog::prompt(&mut self.tui, "Edit", "File name:", "")? else {
            return Ok(());
        };
        if name.is_empty() {
            return Ok(());
        }
        let path = util::resolve_path(&self.panels[self.active].path, &name);
        self.edit_file(&path)
    }

    /// F3 on a folder, as in Far: counts the selected folders, or else the one
    /// under the cursor, where `..` means the current folder. The result shows
    /// in the panel's Size column, not in a dialog.
    fn count_folders(&mut self) -> io::Result<()> {
        let panel = &self.panels[self.active];
        let mut jobs: Vec<(OsString, PathBuf)> = panel
            .entries
            .iter()
            .filter(|e| e.selected && e.is_dir)
            .map(|e| (e.raw.clone(), panel.entry_path(e)))
            .collect();
        if jobs.is_empty() {
            if let Some(entry) = panel.current() {
                let path = if entry.is_up {
                    panel.path.clone()
                } else {
                    panel.entry_path(entry)
                };
                jobs.push((entry.raw.clone(), path));
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (from_tx, from_rx) = mpsc::channel();
        let flag = cancel.clone();
        std::thread::spawn(move || {
            for (raw, path) in jobs {
                let _ = from_tx.send(path.clone());
                // Far counts what a link to a folder points to.
                let root = fs::canonicalize(&path).unwrap_or(path);
                let mut totals = Totals::default();
                let stop = || flag.load(Ordering::Relaxed);
                fsops::scan(&root, &stop, &mut totals);
                if flag.load(Ordering::Relaxed) || tx.send((raw, totals.bytes)).is_err() {
                    return;
                }
            }
        });
        let backdrop = self.tui.screen.clone();
        let mut scanning = PathBuf::new();
        loop {
            let mut finished = false;
            loop {
                match rx.try_recv() {
                    Ok((raw, bytes)) => {
                        if let Some(e) = self.panel().entries.iter_mut().find(|e| e.raw == raw) {
                            e.scanned = Some(bytes);
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        finished = true;
                        break;
                    }
                }
            }
            if finished {
                self.tui.screen = dialog::resized(&backdrop, &self.tui.screen);
                return Ok(());
            }
            while let Ok(path) = from_rx.try_recv() {
                scanning = path;
            }
            self.tui.screen = dialog::resized(&backdrop, &self.tui.screen);
            let width = fixed_box_width(self.tui.screen.w);
            let lines = [
                fit("Scanning the folder", width),
                fit(&fit_left(&scanning.display().to_string(), width), width),
                fit("Esc cancels", width),
            ];
            dialog::draw_message(&mut self.tui.screen, "Scanning", &lines, &[], 0, false);
            self.tui.draw()?;
            if let Some(Input::Key(key)) = self.tui.read(OP_TICK)? {
                if cancels(key) {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    /// Text describing what the operation applies to.
    fn describe(sources: &[PathBuf]) -> String {
        match sources {
            [one] => one
                .file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned()),
            many => format!("{} items", many.len()),
        }
    }

    /// Default target of F5 and F6: the passive panel's archive or folder.
    fn other_path(&self) -> String {
        if let Some(view) = &self.panels[1 - self.active].archive {
            return format!("{}:/{}", view.file.display(), view.folder);
        }
        let mut text = self.panels[1 - self.active].path.display().to_string();
        if !text.ends_with('/') {
            text.push('/');
        }
        text
    }

    fn copy_dialog(&mut self, here: bool) -> io::Result<()> {
        if self.panels[self.active].archive.is_some() {
            return self.extract_from_panel(false);
        }
        let sources: Vec<PathBuf> = if here {
            self.panels[self.active]
                .current_path()
                .into_iter()
                .collect()
        } else {
            self.panels[self.active].targets()
        };
        if sources.is_empty() {
            return Ok(());
        }
        let default = if here {
            Self::describe(&sources)
        } else {
            self.other_path()
        };
        let label = format!("Copy {} to:", Self::describe(&sources));
        let mut form = Form::new(vec![
            Field::with_history(&label, &default, Kind::Target),
            Field::check("Copy contents of symbolic links", false),
        ])
        .with_db(&self.db);
        if !form.run(&mut self.tui, "Copy")? || form.text(0).is_empty() {
            return Ok(());
        }
        let target = form.text(0);
        // The other panel's archive: add to it, as Far does.
        if let Some(folder) = self.passive_archive_folder(here, &target) {
            return self.add_to_passive(false, folder);
        }
        if here && target == default && !sources[0].to_str().is_some() {
            // The box shows a lossy name. Unedited, it would name another file.
            return Ok(());
        }
        let target = literal_if_unedited(here, target, &default);
        self.db.add(Kind::Target, &target);
        let options = CopyOptions {
            follow_symlinks: form.checked(1),
        };
        let base = self.panels[self.active].path.clone();
        let items = sources.clone();
        let summary = self.run_op("Copy", move |ui| {
            fsops::copy_items(&items, &target, &base, &options, ui)
        })?;
        self.after_op(&summary);
        Ok(())
    }

    fn move_dialog(&mut self, here: bool) -> io::Result<()> {
        if self.panels[self.active].archive.is_some() {
            return self.extract_from_panel(true);
        }
        let sources: Vec<PathBuf> = if here {
            self.panels[self.active]
                .current_path()
                .into_iter()
                .collect()
        } else {
            self.panels[self.active].targets()
        };
        if sources.is_empty() {
            return Ok(());
        }
        let default = if here {
            Self::describe(&sources)
        } else {
            self.other_path()
        };
        let label = format!("Rename or move {} to:", Self::describe(&sources));
        let db = self.db.clone();
        let Some(target) = dialog::prompt_history(
            &mut self.tui,
            &db,
            Kind::Target,
            "Rename/Move",
            &label,
            &default,
        )?
        else {
            return Ok(());
        };
        if target.is_empty() {
            return Ok(());
        }
        if let Some(folder) = self.passive_archive_folder(here, &target) {
            return self.add_to_passive(true, folder);
        }
        if here && target == default && !sources[0].to_str().is_some() {
            // The box shows a lossy name. Unedited, it would rename the file.
            return Ok(());
        }
        // An unedited name renames nothing. It must not be read as a path either:
        // a file named `~` would go to the home folder.
        if here && target == default {
            return Ok(());
        }
        let base = self.panels[self.active].path.clone();
        let dest_name = (sources.len() == 1)
            .then(|| fsops::resolve_dest(&sources[0], &target, &base, false))
            .filter(|d| d.parent() == Some(base.as_path()))
            .and_then(|d| d.file_name().map(|n| n.to_os_string()));
        let items = sources.clone();
        let summary = self.run_op("Rename/Move", move |ui| {
            fsops::move_items(&items, &target, &base, ui)
        })?;
        self.after_op(&summary);
        if let Some(name) = dest_name {
            self.panel().goto_name(&name);
        }
        Ok(())
    }

    fn link_dialog(&mut self) -> io::Result<()> {
        let Some(source) = self.panels[self.active].current_path() else {
            return Ok(());
        };
        let name = source
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let default = format!("{}{name}", self.other_path());
        let mut form = Form::new(vec![
            Field::Label(format!("Link to: {}", source.display())),
            Field::text("Link name:", &default),
            Field::check("Symbolic link (off: hard link)", true),
        ]);
        if !form.run(&mut self.tui, "Create link")? || form.text(1).is_empty() {
            return Ok(());
        }
        let link = util::resolve_path(&self.panels[self.active].path, &form.text(1));
        match fsops::make_link(&source, &link, form.checked(2)) {
            Ok(()) => self.reload_all(),
            Err(e) => {
                let text = format!("{}\n{e}", link.display());
                dialog::alert(&mut self.tui, "Create link", &text)?;
            }
        }
        Ok(())
    }

    fn mkdir_dialog(&mut self) -> io::Result<()> {
        let Some(name) = dialog::prompt(&mut self.tui, "Make folder", "Create the folder:", "")?
        else {
            return Ok(());
        };
        if name.is_empty() {
            return Ok(());
        }
        if self.refuse_nested(self.active, "Make folder")? {
            return Ok(());
        }
        if let Some(view) = &self.panels[self.active].archive {
            let Some(inner) = archive::safe_name(&archive::join_inner(&view.folder, &name)) else {
                return dialog::alert(&mut self.tui, "Make folder", "That name is not allowed");
            };
            let (file, format) = (view.file.clone(), view.format);
            let summary = self.run_op("Make folder", move |ui| {
                archive::make_folder(&file, format, &inner, ui)
            })?;
            self.after_op(&summary);
            return Ok(());
        }
        let path = util::resolve_path(&self.panels[self.active].path, &name);
        match fs::create_dir_all(&path) {
            Ok(()) => {
                self.reload_all();
                if path.parent() == Some(self.panels[self.active].path.as_path()) {
                    if let Some(leaf) = path.file_name() {
                        let leaf = leaf.to_os_string();
                        self.panel().goto_name(&leaf);
                    }
                }
            }
            Err(e) => {
                let text = format!("{}\n{e}", path.display());
                dialog::alert(&mut self.tui, "Make folder", &text)?;
            }
        }
        Ok(())
    }

    /// Shift+F8: the item under the cursor, whatever is selected.
    fn delete_current(&mut self) -> io::Result<()> {
        let selected: Vec<OsString> = self.panels[self.active]
            .entries
            .iter()
            .filter(|e| e.selected)
            .map(|e| e.raw.clone())
            .collect();
        self.panel().clear_selection();
        let result = self.delete_dialog(false);
        for entry in &mut self.panel().entries {
            entry.selected = selected.contains(&entry.raw);
        }
        result
    }

    fn delete_dialog(&mut self, permanent: bool) -> io::Result<()> {
        if self.panels[self.active].archive.is_some() {
            return self.delete_in_archive();
        }
        let sources = self.panels[self.active].targets();
        if sources.is_empty() {
            return Ok(());
        }
        let question = if permanent {
            "Permanently delete, with no way to restore:"
        } else {
            "Move to the trash:"
        };
        let lines = vec![question.to_string(), Self::describe(&sources)];
        let title = if permanent {
            "Delete permanently"
        } else {
            "Delete"
        };
        let answer = dialog::message(
            &mut self.tui,
            title,
            &lines,
            &["Delete", "Cancel"],
            permanent,
        )?;
        if answer != Some(0) {
            return Ok(());
        }
        let items = sources.clone();
        let summary = self.run_op(title, move |ui| fsops::delete_items(&items, permanent, ui))?;
        self.after_op(&summary);
        Ok(())
    }

    fn attributes_dialog(&mut self) -> io::Result<()> {
        let panel = &self.panels[self.active];
        let sources = panel.targets();
        if sources.is_empty() {
            return Ok(());
        }
        let single = (sources.len() == 1)
            .then(|| panel.current().cloned())
            .flatten();
        let (owner, group): (String, String) = match (&single, fs::symlink_metadata(&sources[0])) {
            (Some(_), Ok(meta)) => (fsops::user_name(meta.uid()), fsops::group_name(meta.gid())),
            _ => Default::default(),
        };
        // As in Far, a box shows [?] where the items differ, and with folders
        // every box can be made [?], which leaves that bit alone.
        let metas: Vec<fs::Metadata> = sources
            .iter()
            .filter_map(|p| fs::symlink_metadata(p).ok())
            .filter(|m| !m.file_type().is_symlink())
            .collect();
        let initial = mode_states(metas.iter().map(|m| m.mode()));
        let folders = metas.iter().any(|m| m.is_dir());
        let row = |i: usize| -> Vec<Option<bool>> { initial[i * 3..i * 3 + 3].to_vec() };
        let mut form = Form::new(vec![
            Field::Label(Self::describe(&sources)),
            Field::text(
                "&Permissions (octal, ? keeps a digit):",
                &mode_text(&initial),
            ),
            Field::boxes("Owner", &["Read", "Write", "Execute"], &row(1), folders),
            Field::boxes("Group", &["Read", "Write", "Execute"], &row(2), folders),
            Field::boxes("Others", &["Read", "Write", "Execute"], &row(3), folders),
            Field::boxes(
                "Special",
                &["Set UID", "Set GID", "Sticky"],
                &row(0),
                folders,
            ),
            Field::text("&Owner (empty keeps it):", &owner),
            Field::text("&Group (empty keeps it):", &group),
            Field::check("Apply to folder &contents", false),
        ])
        .on_change(move |fields, focus| sync_mode_fields(fields, focus, &initial));
        if !form.run(&mut self.tui, "Attributes")? {
            return Ok(());
        }
        let mut change = AttrChange {
            recursive: form.checked(8),
            ..Default::default()
        };
        let (mode_text_now, owner_text, group_text) = (form.text(1), form.text(6), form.text(7));
        let mut states = boxes_states(&form.fields);
        if mode_text_now != mode_text(&states) {
            // Typed and confirmed with Enter before the boxes followed it.
            let Some(typed) = parse_mode_states(&mode_text_now, &initial) else {
                return dialog::alert(
                    &mut self.tui,
                    "Attributes",
                    "Permissions must be octal, like 644 or 0755",
                );
            };
            states = typed;
        }
        change.mode = mode_change(&initial, &states);
        if field_changed(&owner_text, &owner) {
            let Some(value) = fsops::lookup_user(owner_text.trim()) else {
                return dialog::alert(
                    &mut self.tui,
                    "Attributes",
                    &format!("Unknown user: {owner_text}"),
                );
            };
            change.uid = Some(value);
        }
        if field_changed(&group_text, &group) {
            let Some(value) = fsops::lookup_group(group_text.trim()) else {
                return dialog::alert(
                    &mut self.tui,
                    "Attributes",
                    &format!("Unknown group: {group_text}"),
                );
            };
            change.gid = Some(value);
        }
        let items = sources.clone();
        let summary = self.run_op("Attributes", move |ui| {
            fsops::set_attributes(&items, &change, ui)
        })?;
        self.after_op(&summary);
        Ok(())
    }

    /// Extracts the item under the cursor to a private folder.
    fn extract_current_to_scratch(&mut self) -> io::Result<Option<(ScratchDir, PathBuf)>> {
        let panel = &self.panels[self.active];
        let (Some(view), Some(entry)) = (&panel.archive, panel.current()) else {
            return Ok(None);
        };
        let (file, format, folder) = (view.file.clone(), view.format, view.folder.clone());
        let name = entry.name.clone();
        self.extract_to_scratch(&file, format, &folder, &name)
    }

    /// Extracts the entry `name` of `folder` in an archive to a private folder.
    fn extract_to_scratch(
        &mut self,
        file: &Path,
        format: Format,
        folder: &str,
        name: &str,
    ) -> io::Result<Option<(ScratchDir, PathBuf)>> {
        let (file, folder) = (file.to_path_buf(), folder.to_string());
        let scratch = match ScratchDir::new() {
            Ok(scratch) => scratch,
            Err(e) => {
                let text = e.to_string();
                dialog::alert(&mut self.tui, "Archive", &text)?;
                return Ok(None);
            }
        };
        let request = ExtractRequest {
            items: vec![archive::join_inner(&folder, name)],
            base: folder,
            dest: scratch.path().to_path_buf(),
        };
        let summary = self.run_op("Extract", move |ui| {
            archive::extract(&file, format, &request, ui)
        })?;
        let path = scratch.path().join(name);
        if summary.cancelled || fs::symlink_metadata(&path).is_err() {
            return Ok(None);
        }
        Ok(Some((scratch, path)))
    }

    /// F3 inside an archive: views a temporary copy.
    fn view_in_archive(&mut self) -> io::Result<()> {
        let Some((scratch, path)) = self.extract_current_to_scratch()? else {
            return Ok(());
        };
        let db = self.db.clone();
        let exit = viewer::run(
            &mut self.tui,
            &path,
            &mut self.keybar,
            &mut self.clipboard,
            &db,
        );
        self.draw_main();
        drop(scratch);
        match exit {
            Ok(ViewerExit::Edit(line)) => self.edit_in_archive_at(line),
            Ok(_) => Ok(()),
            Err(e) => dialog::alert(&mut self.tui, "Viewer", &e.to_string()),
        }
    }

    /// F4 inside an archive: edits a temporary copy and offers to put it back.
    fn edit_in_archive(&mut self) -> io::Result<()> {
        self.edit_in_archive_at(0)
    }

    /// Edits the current archive entry with line `start_line`, from 0, at the top.
    fn edit_in_archive_at(&mut self, start_line: usize) -> io::Result<()> {
        if self.refuse_nested(self.active, "Edit")? {
            return Ok(());
        }
        let panel = &self.panels[self.active];
        let (Some(view), Some(entry)) = (&panel.archive, panel.current()) else {
            return Ok(());
        };
        let (file, format, folder) = (view.file.clone(), view.format, view.folder.clone());
        let name = entry.name.clone();
        self.edit_archive_entry(&file, format, &folder, &name, start_line)
    }

    /// Edits the entry `name` of `folder` in an archive from a temporary copy,
    /// and offers to put it back when the editor closes with it changed.
    fn edit_archive_entry(
        &mut self,
        file: &Path,
        format: Format,
        folder: &str,
        name: &str,
        start_line: usize,
    ) -> io::Result<()> {
        let archive_stamp = file_stamp(file);
        let Some((scratch, path)) = self.extract_to_scratch(file, format, folder, name)? else {
            return Ok(());
        };
        let before = fs::read(&path).ok();
        let db = self.db.clone();
        let mut ctx = EditorContext {
            clipboard: &mut self.clipboard,
            keybar: &mut self.keybar,
            db: &db,
            active_name: None,
            passive_name: None,
            start_line,
        };
        editor::run(&mut self.tui, &path, &mut ctx)?;
        self.draw_main();
        if fs::read(&path).ok() == before {
            return Ok(());
        }
        let newer = file_stamp(file) != archive_stamp;
        if self.offer_back(file, format, folder, &path, newer)? == OfferBack::Failed {
            // Keep the edited file rather than lose it with the copy.
            scratch.keep();
            let text = format!("The changes are kept in {}", path.display());
            dialog::alert(&mut self.tui, "Archive", &text)?;
        }
        Ok(())
    }

    /// F5 and F6 inside an archive.
    fn extract_from_panel(&mut self, moving: bool) -> io::Result<()> {
        if moving && self.refuse_nested(self.active, "Move")? {
            return Ok(());
        }
        let panel = &self.panels[self.active];
        let Some(view) = &panel.archive else {
            return Ok(());
        };
        let items = panel.archive_targets();
        if items.is_empty() {
            return Ok(());
        }
        let (file, format, folder) = (view.file.clone(), view.format, view.folder.clone());
        let base_dir = panel.path.clone();
        let default = self.other_path();
        let what = match items.as_slice() {
            [one] => one.rsplit('/').next().unwrap_or(one).to_string(),
            many => format!("{} items", many.len()),
        };
        let verb = if moving { "Move" } else { "Extract" };
        let db = self.db.clone();
        let Some(target) = dialog::prompt_history(
            &mut self.tui,
            &db,
            Kind::Target,
            verb,
            &format!("{verb} {what} to:"),
            &default,
        )?
        else {
            return Ok(());
        };
        if target.is_empty() {
            return Ok(());
        }
        if target == default && self.refuse_nested(1 - self.active, verb)? {
            return Ok(());
        }
        let passive = self.panels[1 - self.active]
            .archive
            .as_ref()
            .filter(|_| target == default)
            .map(|v| (v.file.clone(), v.format, v.folder.clone()));
        if passive.as_ref().is_some_and(|(other, _, _)| *other == file) {
            let text = "The source and target are the same archive";
            return dialog::alert(&mut self.tui, "Archive", text);
        }
        let dest = util::resolve_path(&base_dir, &target);
        let summary = self.run_op(verb, move |ui| {
            let mut request = ExtractRequest {
                items: items.clone(),
                base: folder,
                dest,
            };
            let mut scratch = None;
            if passive.is_some() {
                match ScratchDir::new() {
                    Ok(dir) => {
                        request.dest = dir.path().to_path_buf();
                        scratch = Some(dir);
                    }
                    Err(e) => {
                        ui.error(&file, &e.to_string());
                        return OpSummary {
                            skipped: 1,
                            ..Default::default()
                        };
                    }
                }
            }
            let mut summary = archive::extract(&file, format, &request, ui);
            if let (Some((other, other_format, other_folder)), Some(dir), false, 0) =
                (passive, &scratch, summary.cancelled, summary.skipped)
            {
                let sources: Vec<PathBuf> = fs::read_dir(dir.path())
                    .map(|names| names.flatten().map(|e| e.path()).collect())
                    .unwrap_or_default();
                summary = archive::add(&other, other_format, &other_folder, &sources, ui);
            }
            // Only remove what is known to have arrived.
            if moving && !summary.cancelled && summary.skipped == 0 {
                return archive::delete(&file, format, &items, ui);
            }
            summary
        })?;
        self.after_op(&summary);
        Ok(())
    }

    /// F5 and F6 with an archive on the passive panel.
    /// The folder inside the other panel's archive that the target of F5 or
    /// F6 names, as `file.zip:/folder`, if it names one. Anything else is a
    /// path on disk.
    fn passive_archive_folder(&self, here: bool, target: &str) -> Option<String> {
        let view = self.panels[1 - self.active]
            .archive
            .as_ref()
            .filter(|_| !here)?;
        let prefix = format!("{}:", view.file.display());
        let rest = target.strip_prefix(&prefix)?;
        let folder = rest.trim_matches('/');
        let safe = folder.is_empty() || archive::safe_name(folder).as_deref() == Some(folder);
        // An unsafe folder still names the archive; adding refuses it below.
        Some(if safe {
            folder.to_string()
        } else {
            "..".to_string()
        })
    }

    fn add_to_passive(&mut self, moving: bool, folder: String) -> io::Result<()> {
        if folder == ".." {
            let text = "That folder cannot be inside the archive";
            return dialog::alert(&mut self.tui, "Add to archive", text);
        }
        if self.refuse_nested(1 - self.active, "Add to archive")? {
            return Ok(());
        }
        let sources = self.panels[self.active].targets();
        let Some(view) = &self.panels[1 - self.active].archive else {
            return Ok(());
        };
        if sources.is_empty() {
            return Ok(());
        }
        let (file, format) = (view.file.clone(), view.format);
        let verb = if moving {
            "Move to archive"
        } else {
            "Add to archive"
        };
        // The Copy or Move dialog, left on the archive, was the confirmation.
        let summary = self.run_op(verb, move |ui| {
            add_then_remove(
                &file,
                format,
                &folder,
                &sources,
                moving,
                archive::Level::Normal,
                ui,
            )
        })?;
        self.after_op(&summary);
        Ok(())
    }

    fn delete_in_archive(&mut self) -> io::Result<()> {
        if self.refuse_nested(self.active, "Delete")? {
            return Ok(());
        }
        let panel = &self.panels[self.active];
        let Some(view) = &panel.archive else {
            return Ok(());
        };
        let items = panel.archive_targets();
        if items.is_empty() {
            return Ok(());
        }
        let (file, format) = (view.file.clone(), view.format);
        let lines = vec![
            "Delete from the archive, with no way to restore:".to_string(),
            match items.as_slice() {
                [one] => one.clone(),
                many => format!("{} items", many.len()),
            },
        ];
        let answer = dialog::message(
            &mut self.tui,
            "Delete from archive",
            &lines,
            &["Delete", "Cancel"],
            true,
        )?;
        if answer != Some(0) {
            return Ok(());
        }
        let summary = self.run_op("Delete from archive", move |ui| {
            archive::delete(&file, format, &items, ui)
        })?;
        self.after_op(&summary);
        Ok(())
    }

    /// Shift+F1: packs the selection into a new or existing archive.
    /// Shift+F1: packs the selection into a new or existing archive, in a
    /// dialog laid out as ArcLite's Create archive.
    fn archive_add(&mut self) -> io::Result<()> {
        if self.panels[self.active].archive.is_some() {
            let text = "Leave the archive first, or use F5 from the other panel";
            return dialog::alert(&mut self.tui, "Create archive", text);
        }
        let sources = self.panels[self.active].targets();
        if sources.is_empty() {
            return Ok(());
        }
        let base = self.panels[self.active].path.clone();
        let stem = match sources.as_slice() {
            [one] => one
                .file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned()),
            _ => base
                .file_name()
                .map_or("archive".to_string(), |n| n.to_string_lossy().into_owned()),
        };
        let setting = |key: &str| self.db.setting(key);
        let format = setting("archive.format")
            .and_then(|ext| FORMATS.into_iter().find(|f| f.extension() == ext))
            .unwrap_or(Format::Zip);
        let level = setting("archive.level")
            .and_then(|name| archive::LEVELS.into_iter().find(|l| l.name() == name))
            .unwrap_or_default();
        let size = setting("archive.volume_size").unwrap_or_else(|| "100M".to_string());
        let append = setting("archive.append").is_none_or(|v| v == "1");
        let name = format!("{stem}.{}", format.extension());
        let format_names: Vec<&str> = FORMATS.iter().map(|f| f.extension()).collect();
        let level_names: Vec<&str> = archive::LEVELS.iter().map(|l| l.name()).collect();
        let at = |list: &[&str], item: &str| list.iter().position(|n| *n == item).unwrap_or(0);
        let mut form = Form::new(vec![
            Field::with_history("Archive &path:", &name, Kind::Target),
            Field::check("&Append extension", append),
            Field::Separator,
            Field::Label("Select archiver:".to_string()),
            Field::radio("", &format_names, at(&format_names, format.extension())),
            Field::Separator,
            Field::Label("Compression level:".to_string()),
            Field::radio("", &level_names, at(&level_names, level.name())),
            Field::Separator,
            Field::check("Split into &volumes", false),
            Field::text("Volume size:", &size).laid_out(dialog::TextLayout::Beside),
            Field::check("&Delete files after archiving", false),
            Field::Separator,
        ])
        .with_buttons(&["OK", "Cancel"])
        .with_db(&self.db)
        .on_change(|fields, focus| {
            // Choosing an archiver changes the extension typed, as ArcLite does.
            if focus != ARC_FORMAT {
                return;
            }
            let Some(Field::Radio { chosen, .. }) = fields.get(ARC_FORMAT) else {
                return;
            };
            let format = FORMATS[*chosen];
            if let Some(Field::Text { edit, .. }) = fields.get_mut(ARC_PATH) {
                let text = edit.text();
                if archive::detect_writable(Path::new(&text)).is_some_and(|f| f != format) {
                    edit.set(&format!("{}.{}", archive::stem(&text), format.extension()));
                }
            }
        });
        if form.run_buttons(&mut self.tui, "Create archive")? != Some(0) {
            return Ok(());
        }
        let mut text = form.text(ARC_PATH).trim().to_string();
        if text.is_empty() {
            return Ok(());
        }
        let append = form.checked(ARC_APPEND);
        let chosen = FORMATS[form.chosen(ARC_FORMAT)];
        let level = archive::LEVELS[form.chosen(ARC_LEVEL)];
        // A name with a known extension says its format; one without gets the
        // chosen archiver's extension when Append extension is on.
        let format = match archive::detect_writable(Path::new(&text)) {
            Some(named) => named,
            None => {
                if append {
                    text = format!("{text}.{}", chosen.extension());
                }
                chosen
            }
        };
        if !format.is_available() {
            let message = format!("{} is not installed", format.tool().unwrap_or_default());
            return dialog::alert(&mut self.tui, "Create archive", &message);
        }
        let volume_size = if form.checked(ARC_SPLIT) {
            let Some(size) = archive::parse_volume_size(&form.text(ARC_SIZE)) else {
                return dialog::alert(&mut self.tui, "Create archive", "Invalid volume size");
            };
            self.db
                .set_setting("archive.volume_size", form.text(ARC_SIZE).trim());
            Some(size)
        } else {
            None
        };
        self.db.add(Kind::Target, &text);
        self.db.set_setting("archive.format", format.extension());
        self.db.set_setting("archive.level", level.name());
        self.db
            .set_setting("archive.append", if append { "1" } else { "0" });
        let file = util::resolve_path(&base, &text);
        let moving = form.checked(ARC_DELETE);
        let target = file.clone();
        let summary = self.run_op("Create archive", move |ui| match volume_size {
            Some(size) => {
                // With a move, the archive is read back before it is cut, and
                // the sources go only once every volume is written.
                let made = archive::add_split(&target, format, &sources, size, moving, level, ui);
                if !moving || made.cancelled || made.skipped > 0 {
                    return made;
                }
                fsops::remove_moved(&sources, ui)
            }
            None => add_then_remove(&target, format, "", &sources, moving, level, ui),
        })?;
        self.after_op(&summary);
        // The cursor goes to the new archive, or to its first volume.
        let shown = match volume_size {
            Some(_) => archive::volume_path(&file, 1),
            None => file.clone(),
        };
        if shown.parent() == Some(base.as_path()) {
            if let Some(leaf) = shown.file_name() {
                let leaf = leaf.to_os_string();
                self.panel().goto_name(&leaf);
            }
        }
        Ok(())
    }

    /// Archives chosen on a normal panel.
    fn chosen_archives(&self) -> Vec<(PathBuf, Format)> {
        self.panels[self.active]
            .targets()
            .into_iter()
            .filter_map(|path| {
                archive::detect(&path)
                    .or_else(|| archive::detect_volumes(&path))
                    .map(|format| (path, format))
            })
            .collect()
    }

    /// Shift+F2: unpacks the chosen archives, or the items in the open one.
    fn archive_extract(&mut self) -> io::Result<()> {
        if self.panels[self.active].archive.is_some() {
            return self.extract_from_panel(false);
        }
        let archives = self.chosen_archives();
        if archives.is_empty() {
            return dialog::alert(&mut self.tui, "Extract", "Choose an archive first");
        }
        let passive = &self.panels[1 - self.active];
        let mut default = passive.path.display().to_string();
        if !default.ends_with('/') {
            default.push('/');
        }
        let mut form = Form::new(vec![
            Field::with_history("Extract &to", &default, Kind::Target),
            Field::check("&Into a folder named after the archive", false),
        ])
        .with_db(&self.db);
        if !form.run(&mut self.tui, "Extract")? || form.text(0).is_empty() {
            return Ok(());
        }
        self.db.add(Kind::Target, &form.text(0));
        let dest = util::resolve_path(&self.panels[self.active].path, &form.text(0));
        let own_folder = form.checked(1);
        let summary = self.run_op("Extract", move |ui| {
            let mut total = OpSummary::default();
            for (file, format) in &archives {
                let mut target = dest.clone();
                if own_folder {
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    target.push(archive::stem(name.strip_suffix(".001").unwrap_or(&name)));
                }
                let request = ExtractRequest {
                    dest: target,
                    ..Default::default()
                };
                // A split archive is extracted from its volumes joined.
                let joined = match archive::join_if_split(file, &|| ui.cancelled()) {
                    Ok(joined) => joined,
                    Err(e) => {
                        ui.error(file, &e.to_string());
                        total.skipped += 1;
                        continue;
                    }
                };
                let source = joined.as_ref().map_or(file.as_path(), |(_, p)| p.as_path());
                let one = archive::extract(source, *format, &request, ui);
                total.done += one.done;
                total.skipped += one.skipped;
                total.cancelled = one.cancelled;
                if one.cancelled {
                    break;
                }
            }
            total
        })?;
        self.after_op(&summary);
        Ok(())
    }

    /// Shift+F3: commands for the current archive.
    fn archive_commands(&mut self) -> io::Result<()> {
        let panel = &self.panels[self.active];
        let target = match &panel.archive {
            Some(view) => Some((view.file.clone(), view.format)),
            None => self.chosen_archives().into_iter().next(),
        };
        let Some((file, format)) = target else {
            return dialog::alert(&mut self.tui, "Archive commands", "Choose an archive first");
        };
        let items = vec!["Test archive".to_string()];
        if dialog::menu(&mut self.tui, "Archive commands", &items, 0)? != Some(0) {
            return Ok(());
        }
        if !format.is_available() {
            let text = format!("{} is not installed", format.tool().unwrap_or_default());
            return dialog::alert(&mut self.tui, "Test archive", &text);
        }
        self.show_wait("Test archive", "Reading the whole archive...")?;
        let joined = archive::join_if_split(&file, &|| false);
        let tested = joined.and_then(|joined| {
            let source = joined.as_ref().map_or(file.as_path(), |(_, p)| p.as_path());
            archive::test(source, format)
        });
        let text = match tested {
            Ok(count) => format!("No errors found in {count} items"),
            Err(e) => format!("The archive is damaged:\n{e}"),
        };
        dialog::alert(&mut self.tui, "Test archive", &text)
    }

    /// Refreshes panels. The selection clears only after complete success, so
    /// a partial failure leaves it in place for another attempt.
    fn after_op(&mut self, summary: &OpSummary) {
        self.reload_all();
        if !summary.cancelled && summary.skipped == 0 {
            self.panel().clear_selection();
        }
    }

    fn group_dialog(&mut self, select: bool) -> io::Result<()> {
        let title = if select { "Select" } else { "Unselect" };
        let masks = self.masks.clone();
        let db = self.db.clone();
        let Some(text) = dialog::prompt_history(
            &mut self.tui,
            &db,
            Kind::Mask,
            title,
            "Mask (several: comma separated):",
            &masks,
        )?
        else {
            return Ok(());
        };
        if !text.is_empty() {
            self.panel().select_mask(&text, select);
            self.masks = text;
        }
        Ok(())
    }

    /// Runs an operation on a worker thread, showing progress and dialogs.
    fn run_op<F>(&mut self, title: &str, work: F) -> io::Result<OpSummary>
    where
        F: FnOnce(&mut ChannelUi) -> OpSummary + Send + 'static,
    {
        let (to_ui, from_worker) = mpsc::channel();
        let (to_worker, from_ui) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut ui = ChannelUi {
            tx: to_ui.clone(),
            rx: from_ui,
            cancel: cancel.clone(),
            last: None,
        };
        let worker = std::thread::spawn(move || {
            let summary = work(&mut ui);
            let _ = to_ui.send(ToUi::Done(summary));
        });
        self.draw_main();
        let backdrop = self.tui.screen.clone();
        let mut progress = Progress::default();
        let summary = loop {
            let mut done = None;
            loop {
                match from_worker.try_recv() {
                    Ok(ToUi::Progress(p)) => progress = p,
                    Ok(ToUi::Done(summary)) => {
                        done = Some(summary);
                        break;
                    }
                    Ok(ToUi::Overwrite(src, dst)) => {
                        self.tui.screen = dialog::resized(&backdrop, &self.tui.screen);
                        let choice = self.ask_overwrite(&src, &dst)?;
                        let _ = to_worker.send(Reply::Overwrite(choice));
                    }
                    Ok(ToUi::Error(path, text)) => {
                        self.tui.screen = dialog::resized(&backdrop, &self.tui.screen);
                        let choice = self.ask_error(&path, &text)?;
                        let _ = to_worker.send(Reply::Error(choice));
                    }
                    Ok(ToUi::Trash(path)) => {
                        self.tui.screen = dialog::resized(&backdrop, &self.tui.screen);
                        let choice = self.ask_trash(&path)?;
                        let _ = to_worker.send(Reply::Trash(choice));
                    }
                    Ok(ToUi::ConfirmDelete(path, ask)) => {
                        self.tui.screen = dialog::resized(&backdrop, &self.tui.screen);
                        let choice = self.ask_delete(&path, ask)?;
                        let _ = to_worker.send(Reply::Delete(choice));
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        done = Some(OpSummary {
                            cancelled: true,
                            ..Default::default()
                        });
                        break;
                    }
                }
            }
            if let Some(summary) = done {
                break summary;
            }
            self.tui.screen = dialog::resized(&backdrop, &self.tui.screen);
            draw_progress(&mut self.tui.screen, title, &progress);
            self.tui.draw()?;
            if let Some(Input::Key(key)) = self.tui.read(OP_TICK)? {
                if cancels(key) {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
        };
        let _ = worker.join();
        Ok(summary)
    }

    fn ask_overwrite(&mut self, src: &Path, dst: &Path) -> io::Result<OverwriteChoice> {
        let describe = |path: &Path| match fs::symlink_metadata(path) {
            Ok(meta) => format!(
                "{} bytes, {}",
                util::group_digits(meta.len()),
                util::format_datetime(meta.mtime())
            ),
            Err(_) => String::new(),
        };
        let lines = vec![
            "The destination already exists:".to_string(),
            dst.display().to_string(),
            format!("New:      {}", describe(src)),
            format!("Existing: {}", describe(dst)),
        ];
        let answer = dialog::message(
            &mut self.tui,
            "Warning",
            &lines,
            &["Overwrite", "Skip", "All", "None", "Cancel"],
            true,
        )?;
        Ok(match answer {
            Some(0) => OverwriteChoice::Overwrite,
            Some(1) => OverwriteChoice::Skip,
            Some(2) => OverwriteChoice::OverwriteAll,
            Some(3) => OverwriteChoice::SkipAll,
            _ => OverwriteChoice::Cancel,
        })
    }

    fn ask_error(&mut self, path: &Path, text: &str) -> io::Result<ErrorChoice> {
        let lines = vec![path.display().to_string(), text.to_string()];
        let answer = dialog::message(
            &mut self.tui,
            "Error",
            &lines,
            &["Retry", "Skip", "Ignore all", "Cancel"],
            true,
        )?;
        Ok(match answer {
            Some(0) => ErrorChoice::Retry,
            Some(1) => ErrorChoice::Skip,
            Some(2) => ErrorChoice::SkipAll,
            _ => ErrorChoice::Cancel,
        })
    }

    /// Far's second question about a delete. Its text comes from `FarEng.lng`.
    fn ask_delete(&mut self, path: &Path, ask: DeleteAsk) -> io::Result<DeleteChoice> {
        let (title, first, last) = match ask {
            DeleteAsk::NonEmptyFolder { to_trash: true } => (
                "Delete folder",
                "The following folder will be moved to the trash:",
                None,
            ),
            DeleteAsk::NonEmptyFolder { to_trash: false } => (
                "Delete folder",
                "The following folder will be deleted:",
                None,
            ),
            DeleteAsk::ReadOnly => (
                "Delete",
                "The file is read only",
                Some("Do you wish to delete it?"),
            ),
        };
        let mut lines = vec![first.to_string(), path.display().to_string()];
        lines.extend(last.map(str::to_string));
        let answer = dialog::message(
            &mut self.tui,
            title,
            &lines,
            &["Delete", "All", "Skip", "Skip all", "Cancel"],
            true,
        )?;
        Ok(match answer {
            Some(0) => DeleteChoice::Delete,
            Some(1) => DeleteChoice::All,
            Some(2) => DeleteChoice::Skip,
            Some(3) => DeleteChoice::SkipAll,
            _ => DeleteChoice::Cancel,
        })
    }

    fn ask_trash(&mut self, path: &Path) -> io::Result<TrashChoice> {
        let lines = vec![
            "This cannot go to the trash:".to_string(),
            path.display().to_string(),
            "Delete it permanently?".to_string(),
        ];
        let answer = dialog::message(
            &mut self.tui,
            "Delete",
            &lines,
            &["Delete", "All", "Skip", "Cancel"],
            true,
        )?;
        Ok(match answer {
            Some(0) => TrashChoice::Delete,
            Some(1) => TrashChoice::DeleteAll,
            Some(2) => TrashChoice::Skip,
            _ => TrashChoice::Cancel,
        })
    }

    /// Alt+F7: asks what to find, then shows the results window, which can
    /// start a new search.
    fn find_dialog(&mut self) -> io::Result<()> {
        while let Some(query) = self.find_form()? {
            if !self.find_results(query)? {
                break;
            }
        }
        Ok(())
    }

    /// The Find file form. `None` when it is cancelled.
    fn find_form(&mut self) -> io::Result<Option<FindQuery>> {
        let mut form = Form::new(vec![
            Field::with_history(
                "File mask (several: comma separated):",
                &self.find_mask,
                Kind::FindMask,
            ),
            Field::with_history(
                "Containing text (optional):",
                &self.find_text,
                Kind::FindText,
            ),
            Field::check("Ignore case of text", true),
        ])
        .with_db(&self.db);
        if !form.run(&mut self.tui, "Find files")? {
            return Ok(None);
        }
        self.find_mask = form.text(0);
        self.find_text = form.text(1);
        self.db.add(Kind::FindMask, &self.find_mask);
        self.db.add(Kind::FindText, &self.find_text);
        let masks = if self.find_mask.is_empty() {
            "*".to_string()
        } else {
            self.find_mask.clone()
        };
        Ok(Some(FindQuery {
            masks,
            text: self.find_text.clone(),
            ignore_case: form.checked(2),
        }))
    }

    /// Runs a search and shows its results as Far's Find file window does,
    /// filling while the search runs. Returns true for New search.
    fn find_results(&mut self, query: FindQuery) -> io::Result<bool> {
        let root = self.panels[self.active].path.clone();
        // In an open archive, as in Far's plugin panels, the search is of the
        // archive from the folder shown, not of the folder holding it.
        let view = self.panels[self.active].archive.as_ref();
        let inside = view.map(|v| (v.file.clone(), v.format, v.folder.clone()));
        let label = view.map(|v| v.label());
        let cancel = Arc::new(AtomicBool::new(false));
        let rx = spawn_search(
            &query,
            root.clone(),
            inside.clone(),
            label.clone(),
            cancel.clone(),
        );
        let stop = || cancel.store(true, Ordering::Relaxed);
        let title = format!("Find file: {}", query.masks);
        let mut list = FindList::new();
        let mut targets: Vec<HitTarget> = Vec::new();
        let mut searching_in = label.clone().unwrap_or_else(|| util::tilde(&root));
        self.draw_main();
        let mut backdrop = self.tui.screen.clone();
        loop {
            loop {
                match rx.try_recv() {
                    Ok(SearchMsg::Hit(found, target)) => {
                        list.push(found);
                        targets.push(target);
                    }
                    Ok(SearchMsg::In(folder)) => searching_in = folder,
                    Ok(SearchMsg::Done) | Err(mpsc::TryRecvError::Disconnected) => {
                        list.finish();
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let (files, folders) = list.counts();
            let status = if list.done {
                format!("Search done. Found files: {files}, folders: {folders}")
            } else {
                format!("Searching in {searching_in}. Files: {files}, folders: {folders}")
            };
            self.tui.screen = dialog::resized(&backdrop, &self.tui.screen);
            list.draw(&mut self.tui.screen, &title, &status);
            self.tui.draw()?;
            let Some(Input::Key(key)) = self.tui.read(OP_TICK)? else {
                continue;
            };
            let list_command = list.handle(key);
            match list_command {
                Command::None => {}
                Command::Stop => stop(),
                Command::Cancel => {
                    stop();
                    return Ok(false);
                }
                Command::NewSearch => {
                    stop();
                    return Ok(true);
                }
                Command::GoTo(i) => {
                    stop();
                    match &targets[i] {
                        HitTarget::File(path) => self.jump_to(path)?,
                        HitTarget::Inner(inner) => self.panel().goto_archive_path(inner),
                    }
                    return Ok(false);
                }
                Command::View(i) | Command::Edit(i) => {
                    // The search goes on meanwhile, as in Far.
                    let edit = matches!(list_command, Command::Edit(_));
                    self.open_found(&targets[i], inside.as_ref(), edit)?;
                    self.draw_main();
                    backdrop = self.tui.screen.clone();
                }
            }
        }
    }

    /// F3 or F4 on a found item. One in an archive is opened from a temporary
    /// copy, and an edited one is offered back to the archive, as the panel's
    /// F4 does. The results window shows again afterwards.
    fn open_found(
        &mut self,
        target: &HitTarget,
        inside: Option<&(PathBuf, Format, String)>,
        edit: bool,
    ) -> io::Result<()> {
        match (target, inside) {
            (HitTarget::File(path), _) if edit => self.edit_file(&path.clone()),
            (HitTarget::File(path), _) => self.view_file(&path.clone()),
            (HitTarget::Inner(inner), Some((file, format, _))) if edit => {
                // As the panel's F4 does: a nested archive is a scratch copy,
                // so a change could not be kept.
                if self.refuse_nested(self.active, "Edit")? {
                    return Ok(());
                }
                let (folder, name) = inner.rsplit_once('/').unwrap_or(("", inner));
                self.edit_archive_entry(file, *format, folder, name, 0)
            }
            (HitTarget::Inner(inner), Some((file, format, _))) => {
                let (folder, name) = inner.rsplit_once('/').unwrap_or(("", inner));
                let Some((scratch, path)) = self.extract_to_scratch(file, *format, folder, name)?
                else {
                    return Ok(());
                };
                let db = self.db.clone();
                let exit = viewer::run(
                    &mut self.tui,
                    &path,
                    &mut self.keybar,
                    &mut self.clipboard,
                    &db,
                );
                drop(scratch);
                match exit {
                    Err(e) => dialog::alert(&mut self.tui, "Viewer", &e.to_string()),
                    Ok(_) => Ok(()),
                }
            }
            (HitTarget::Inner(_), None) => Ok(()),
        }
    }

    /// Opens the folder containing a path with the cursor on it.
    fn jump_to(&mut self, path: &Path) -> io::Result<()> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Ok(());
        };
        let name = name.to_os_string();
        self.navigate(parent, Some(&name))
    }

    fn command_history(&mut self) -> io::Result<()> {
        let items: Vec<String> = self.history.iter().rev().cloned().collect();
        if let Some(i) = dialog::menu(&mut self.tui, "Command history", &items, 0)? {
            self.cmd.set(&items[i]);
        }
        Ok(())
    }

    fn folder_history(&mut self) -> io::Result<()> {
        let paths: Vec<PathBuf> = self.folders.iter().rev().cloned().collect();
        let items: Vec<String> = paths.iter().map(|p| util::tilde(p)).collect();
        if let Some(i) = dialog::menu(&mut self.tui, "Folder history", &items, 0)? {
            self.navigate(&paths[i], None)?;
        }
        Ok(())
    }

    fn view_history(&mut self) -> io::Result<()> {
        let entries: Vec<(PathBuf, bool)> = self.viewed.iter().rev().cloned().collect();
        let items: Vec<String> = entries
            .iter()
            .map(|(p, edited)| {
                format!(
                    "{} {}",
                    if *edited { "Edit:" } else { "View:" },
                    util::tilde(p)
                )
            })
            .collect();
        if let Some(i) = dialog::menu(&mut self.tui, "File view history", &items, 0)? {
            let (path, edited) = entries[i].clone();
            if edited {
                self.edit_file(&path)?;
            } else {
                self.view_file(&path)?;
            }
        }
        Ok(())
    }

    fn location_menu(&mut self, side: usize) -> io::Result<()> {
        let mut paths = vec![PathBuf::from("/")];
        if let Some(home) = util::home_dir() {
            paths.push(home);
        }
        paths.push(self.panels[1 - side].path.clone());
        paths.extend(mount_points());
        let mut unique: Vec<PathBuf> = Vec::new();
        for path in paths {
            if !unique.contains(&path) {
                unique.push(path);
            }
        }
        let items: Vec<String> = unique.iter().map(|p| util::tilde(p)).collect();
        let title = if side == 0 {
            "Left location"
        } else {
            "Right location"
        };
        if let Some(i) = dialog::menu(&mut self.tui, title, &items, 0)? {
            self.panels[side].visible = true;
            self.navigate_side(side, &unique[i], None)?;
            self.active = side;
        }
        Ok(())
    }

    fn sort_menu(&mut self) -> io::Result<()> {
        let orders = [
            ("Name", "Ctrl+F3", Sort::Name),
            ("Extension", "Ctrl+F4", Sort::Ext),
            ("Modified", "Ctrl+F5", Sort::Mtime),
            ("Size", "Ctrl+F6", Sort::Size),
            ("Unsorted", "Ctrl+F7", Sort::Unsorted),
            ("Changed", "Ctrl+F8", Sort::Ctime),
            ("Accessed", "Ctrl+F9", Sort::Atime),
            ("Owner", "Ctrl+F11", Sort::Owner),
        ];
        let items: Vec<String> = orders
            .iter()
            .map(|(n, k, _)| format!("{n:<12}{k}"))
            .collect();
        let current = orders
            .iter()
            .position(|(_, _, s)| *s == self.panels[self.active].sort)
            .unwrap_or(0);
        if let Some(i) = dialog::menu(&mut self.tui, "Sort by", &items, current)? {
            self.panel().set_sort(orders[i].2);
        }
        Ok(())
    }

    fn help(&mut self) -> io::Result<()> {
        dialog::help_list(&mut self.tui, "Help", HELP)
    }

    /// F9: a menu bar with drop-down lists.
    fn top_menu(&mut self) -> io::Result<()> {
        let titles = ["Left", "Files", "Commands", "Right"];
        let backdrop = self.tui.screen.clone();
        let mut bar = usize::from(self.active == 1) * 3;
        let mut item = 0usize;
        let chosen = loop {
            let entries = match bar {
                1 => files_menu(),
                2 => commands_menu(),
                _ => panel_menu(),
            };
            item = item.min(entries.len() - 1);
            self.tui.screen = dialog::resized(&backdrop, &self.tui.screen);
            self.tui.screen.cursor = None;
            draw_top_menu(&mut self.tui.screen, &titles, bar, &entries, item);
            self.tui.draw()?;
            let Some(Input::Key(key)) = self.tui.read(TICK)? else {
                continue;
            };
            match key.code {
                KeyCode::Esc | KeyCode::F(9) | KeyCode::F(10) => break None,
                KeyCode::Left => {
                    bar = (bar + titles.len() - 1) % titles.len();
                    item = 0;
                }
                KeyCode::Right | KeyCode::Tab => {
                    bar = (bar + 1) % titles.len();
                    item = 0;
                }
                KeyCode::Up => item = (item + entries.len() - 1) % entries.len(),
                KeyCode::Down => item = (item + 1) % entries.len(),
                KeyCode::Home => item = 0,
                KeyCode::End => item = entries.len() - 1,
                KeyCode::Enter => break Some((bar, entries[item].2)),
                _ => {}
            }
        };
        self.tui.screen = dialog::resized(&backdrop, &self.tui.screen);
        let Some((bar, action)) = chosen else {
            return Ok(());
        };
        // Left and Right apply to that panel, whichever one is active.
        match (bar, action) {
            (0 | 3, Action::SetView(_) | Action::SetSort(_) | Action::SortMenu) => {
                let saved = self.active;
                self.active = usize::from(bar == 3);
                let result = self.perform(action);
                self.active = saved;
                result
            }
            _ => self.perform(action),
        }
    }
}

/// True when a prefilled attribute field holds a new value.
/// The keys that stop a running operation.
fn cancels(key: Key) -> bool {
    key.code == KeyCode::Esc || (key.mods == CTRL && key.code == KeyCode::Char('c'))
}

/// A prefilled name left unchanged means that very file, even when it looks like
/// a path: a file named `~` must not turn into the home folder.
fn literal_if_unedited(here: bool, target: String, default: &str) -> String {
    if here && target == default {
        format!("./{target}")
    } else {
        target
    }
}

/// `exit` typed as a command ends far, as it does in Far and Midnight Commander.
/// Each command has its own bash, so passing it on would end only that bash. A
/// longer line such as `exit; ls` or `(exit 1)` still goes to bash.
fn is_exit_command(command: &str) -> bool {
    let mut words = command.split_whitespace();
    words.next() == Some("exit")
        && words
            .next()
            .is_none_or(|code| code.bytes().all(|b| b.is_ascii_digit()))
        && words.next().is_none()
}

/// Permission bits in the order of the octal digits: special, owner, group,
/// others, each as read, write, execute (or set UID, set GID, sticky).
const MODE_BITS: [u32; 12] = [
    0o4000, 0o2000, 0o1000, 0o400, 0o200, 0o100, 0o40, 0o20, 0o10, 0o4, 0o2, 0o1,
];

/// The state of each bit across `modes`: set in all, in none, or mixed.
fn mode_states(modes: impl Iterator<Item = u32>) -> [Option<bool>; 12] {
    let (mut all, mut any, mut seen) = (0o7777, 0, false);
    for mode in modes {
        all &= mode;
        any |= mode;
        seen = true;
    }
    if !seen {
        return [None; 12];
    }
    MODE_BITS.map(|bit| match (all & bit != 0, any & bit != 0) {
        (true, _) => Some(true),
        (false, false) => Some(false),
        (false, true) => None,
    })
}

/// Octal text for the states, with `?` for a digit that is not known.
fn mode_text(states: &[Option<bool>; 12]) -> String {
    states
        .chunks(3)
        .map(|digit| {
            digit
                .iter()
                .zip([4, 2, 1])
                .try_fold(0, |n, (s, v)| s.map(|on| n + if on { v } else { 0 }))
                .map_or('?', |n| char::from(b'0' + n))
        })
        .collect()
}

/// Reads octal text such as `644`, `0755` or `07?4`. `?` keeps that digit as
/// it was, and empty text keeps everything.
fn parse_mode_states(text: &str, initial: &[Option<bool>; 12]) -> Option<[Option<bool>; 12]> {
    let text = text.trim();
    if text.is_empty() {
        return Some(*initial);
    }
    let digits: Vec<char> = match text.chars().count() {
        3 => std::iter::once('0').chain(text.chars()).collect(),
        4 => text.chars().collect(),
        _ => return None,
    };
    let mut states = *initial;
    for (d, c) in digits.into_iter().enumerate() {
        if c == '?' {
            continue;
        }
        let n = c.to_digit(8)?;
        for (b, v) in [4, 2, 1].into_iter().enumerate() {
            states[d * 3 + b] = Some(n & v != 0);
        }
    }
    Some(states)
}

/// The states of the four rows of boxes in the attributes dialog.
fn boxes_states(fields: &[Field]) -> [Option<bool>; 12] {
    let mut states = [None; 12];
    // Fields 2 to 4 are owner, group and others, and 5 is the special bits.
    for (digit, field) in [(1, 2), (2, 3), (3, 4), (0, 5)] {
        if let Some(Field::Boxes { states: row, .. }) = fields.get(field) {
            states[digit * 3..digit * 3 + 3].copy_from_slice(&row[..3]);
        }
    }
    states
}

/// Keeps the octal text and the boxes showing the same mode: typing updates
/// the boxes once the text reads as a mode, and a box updates the text.
fn sync_mode_fields(fields: &mut [Field], focus: usize, initial: &[Option<bool>; 12]) {
    if focus == 1 {
        let Some(Field::Text { edit, .. }) = fields.get(1) else {
            return;
        };
        let Some(states) = parse_mode_states(&edit.text(), initial) else {
            return;
        };
        for (digit, field) in [(1, 2), (2, 3), (3, 4), (0, 5)] {
            if let Some(Field::Boxes { states: row, .. }) = fields.get_mut(field) {
                row.copy_from_slice(&states[digit * 3..digit * 3 + 3]);
            }
        }
    } else if (2..=5).contains(&focus) {
        let text = mode_text(&boxes_states(fields));
        if let Some(Field::Text { edit, .. }) = fields.get_mut(1) {
            if edit.text() != text {
                edit.set(&text);
            }
        }
    }
}

/// What to apply: only the bits whose state was changed, as Far does.
fn mode_change(
    initial: &[Option<bool>; 12],
    states: &[Option<bool>; 12],
) -> Option<fsops::ModeChange> {
    let mut change = fsops::ModeChange::default();
    for ((bit, before), after) in MODE_BITS.iter().zip(initial).zip(states) {
        match (before, after) {
            (a, b) if a == b => {}
            (_, Some(true)) => change.set |= bit,
            (_, Some(false)) => change.clear |= bit,
            (_, None) => {}
        }
    }
    (change != fsops::ModeChange::default()).then_some(change)
}

/// What Alt+F7 looks for.
struct FindQuery {
    masks: String,
    text: String,
    ignore_case: bool,
}

/// Where a found item is: on disk, or inside the archive the panel shows.
enum HitTarget {
    File(PathBuf),
    Inner(String),
}

/// What the search thread reports.
enum SearchMsg {
    Hit(Found, HitTarget),
    /// The folder being searched, for the status line.
    In(String),
    Done,
}

/// Starts a search on another thread. `inside` is the open archive, with
/// `label` its name as shown to the user.
fn spawn_search(
    query: &FindQuery,
    root: PathBuf,
    inside: Option<(PathBuf, Format, String)>,
    label: Option<String>,
    cancel: Arc<AtomicBool>,
) -> mpsc::Receiver<SearchMsg> {
    let (tx, rx) = mpsc::channel::<SearchMsg>();
    let masks = query.masks.clone();
    let needle = (!query.text.is_empty()).then(|| query.text.clone().into_bytes());
    let ignore_case = query.ignore_case;
    std::thread::spawn(move || {
        if let Some((file, format, folder)) = inside {
            let label = label.unwrap_or_default();
            let mut ui = QuietUi(cancel);
            let mut sink = |entry: archive::ArcEntry| {
                let (parent, name) = entry.path.rsplit_once('/').unwrap_or(("", &entry.path));
                let found = Found {
                    folder: format!("{label}:/{parent}"),
                    name: name.to_string(),
                    size: entry.size,
                    mtime: entry.mtime,
                    mode: entry.mode,
                    is_dir: entry.is_dir,
                    is_link: entry.is_link,
                };
                let _ = tx.send(SearchMsg::Hit(found, HitTarget::Inner(entry.path.clone())));
            };
            let _ = archive::find(
                &file,
                format,
                &folder,
                &masks,
                needle.as_deref(),
                ignore_case,
                &mut ui,
                &mut sink,
            );
        } else {
            let stop = || cancel.load(Ordering::Relaxed);
            let hit_tx = tx.clone();
            let mut sink = |path: PathBuf| {
                let meta = fs::symlink_metadata(&path).ok();
                let folder = path.parent().map(util::tilde).unwrap_or_default();
                let found = Found {
                    folder,
                    name: path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    size: meta.as_ref().map_or(0, |m| m.len()),
                    mtime: meta.as_ref().map_or(0, |m| m.mtime()),
                    mode: meta.as_ref().map_or(0, |m| m.mode()),
                    is_dir: meta.as_ref().is_some_and(|m| m.is_dir()),
                    is_link: meta.as_ref().is_some_and(|m| m.file_type().is_symlink()),
                };
                let _ = hit_tx.send(SearchMsg::Hit(found, HitTarget::File(path)));
            };
            let in_tx = tx.clone();
            let mut visited = |dir: &Path| {
                let _ = in_tx.send(SearchMsg::In(util::tilde(dir)));
            };
            fsops::find_files(
                &root,
                &masks,
                needle.as_deref(),
                ignore_case,
                &stop,
                &mut sink,
                &mut visited,
            );
        }
        let _ = tx.send(SearchMsg::Done);
    });
    rx
}

/// The `OpUi` of a search in an archive, which extracts to a scratch folder
/// nobody else uses: nothing to ask, and a file that fails is left out.
struct QuietUi(Arc<AtomicBool>);

impl OpUi for QuietUi {
    fn cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    fn progress(&mut self, _: &fsops::Progress) {}
    fn overwrite(&mut self, _: &Path, _: &Path) -> fsops::OverwriteChoice {
        fsops::OverwriteChoice::SkipAll
    }
    fn error(&mut self, _: &Path, _: &str) -> fsops::ErrorChoice {
        fsops::ErrorChoice::SkipAll
    }
    fn trash_fallback(&mut self, _: &Path) -> fsops::TrashChoice {
        fsops::TrashChoice::Cancel
    }
    fn confirm_delete(&mut self, _: &Path, _: fsops::DeleteAsk) -> fsops::DeleteChoice {
        fsops::DeleteChoice::Cancel
    }
}

/// `far:about`, Far's command for version information.
fn is_about_command(command: &str) -> bool {
    command.trim() == "far:about"
}

/// The version and architecture, as on Far's start-up banner.
pub fn version_line() -> String {
    format!(
        "far_linux {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH
    )
}

/// What `far:about` shows: as Far does, the version, the platform and the
/// libraries in use.
fn about_lines() -> Vec<String> {
    let mut lines = vec![
        version_line(),
        env!("CARGO_PKG_DESCRIPTION").to_string(),
        String::new(),
        format!("SQLite {}", rusqlite::version()),
    ];
    // A few to a line, so that the box fits a narrow terminal.
    let libraries: Vec<&str> = env!("FAR_LIBRARIES").split(", ").collect();
    lines.extend(libraries.chunks(3).map(|c| c.join(", ")));
    lines.extend([
        String::new(),
        "MIT licence. Colours follow the Colorer library.".to_string(),
        env!("CARGO_PKG_REPOSITORY").to_string(),
    ]);
    lines
}

/// Lays out names in columns for the console, one screen's worth at most.
fn choice_table(names: &[String], width: usize) -> String {
    const MOST: usize = 200;
    let shown = &names[..names.len().min(MOST)];
    let cell = shown
        .iter()
        .map(|n| str_width(&util::printable(n)))
        .max()
        .unwrap_or(0)
        + 2;
    let columns = (width / cell.max(1)).max(1);
    let mut out = String::new();
    for row in shown.chunks(columns) {
        for name in row {
            out.push_str(&fit(&util::printable(name), cell));
        }
        out.truncate(out.trim_end_matches(' ').len());
        out.push_str("\r\n");
    }
    if names.len() > MOST {
        out.push_str(&format!("…and {} more\r\n", names.len() - MOST));
    }
    out
}

fn field_changed(text: &str, prefilled: &str) -> bool {
    !text.trim().is_empty() && text.trim() != prefilled.trim()
}

/// Fields of the Create archive dialog.
const ARC_PATH: usize = 0;
const ARC_APPEND: usize = 1;
const ARC_FORMAT: usize = 4;
const ARC_LEVEL: usize = 7;
const ARC_SPLIT: usize = 9;
const ARC_SIZE: usize = 10;
const ARC_DELETE: usize = 11;

/// Adds files to an archive. With `moving`, the sources are removed only after
/// nothing was skipped and the archive reads back without errors.
fn add_then_remove(
    file: &Path,
    format: Format,
    folder: &str,
    sources: &[PathBuf],
    moving: bool,
    level: archive::Level,
    ui: &mut ChannelUi,
) -> OpSummary {
    let summary = archive::add_with(file, format, folder, sources, level, ui);
    if !moving || summary.cancelled || summary.skipped > 0 {
        return summary;
    }
    if let Err(e) = archive::test(file, format) {
        ui.error(file, &e.to_string());
        return OpSummary {
            skipped: 1,
            ..summary
        };
    }
    fsops::remove_moved(sources, ui)
}

/// Maps the remaining hot keys to actions.
fn key_action(key: Key, enhanced: bool) -> Option<Action> {
    let shift_ctrl = CTRL | SHIFT;
    Some(match (key.mods, key.code) {
        (NONE, KeyCode::F(1)) => Action::Help,
        (SHIFT, KeyCode::F(1)) => Action::ArchiveAdd,
        (SHIFT, KeyCode::F(2)) => Action::ArchiveExtract,
        (SHIFT, KeyCode::F(3)) => Action::ArchiveCommands,
        (NONE, KeyCode::F(3)) => Action::View,
        (NONE, KeyCode::F(4)) => Action::Edit,
        (ALT, KeyCode::F(3)) => Action::ViewAlt,
        (ALT, KeyCode::F(4)) => Action::EditAlt,
        (m, KeyCode::F(3)) if m == shift_ctrl => Action::ViewInternal,
        (m, KeyCode::F(4)) if m == shift_ctrl => Action::EditInternal,
        (m, KeyCode::PageDown) if m == shift_ctrl => Action::OpenArchive,
        (SHIFT, KeyCode::F(4)) => Action::NewFile,
        (NONE, KeyCode::F(5)) => Action::Copy,
        (SHIFT, KeyCode::F(5)) => Action::CopyHere,
        (NONE, KeyCode::F(6)) => Action::Move,
        (SHIFT, KeyCode::F(6)) => Action::RenameHere,
        (ALT, KeyCode::F(6)) => Action::Link,
        (NONE, KeyCode::F(7)) => Action::MkDir,
        (ALT, KeyCode::F(7)) => Action::FindFiles,
        (NONE, KeyCode::F(8)) => Action::Trash,
        (SHIFT, KeyCode::F(8)) => Action::DeleteCurrent,
        (ALT, KeyCode::F(8)) => Action::CommandHistory,
        (NONE, KeyCode::F(10)) => Action::Quit,
        (ALT, KeyCode::F(11)) => Action::ViewHistory,
        (ALT, KeyCode::F(12)) => Action::FolderHistory,
        (ALT, KeyCode::F(1)) => Action::Location(0),
        (ALT, KeyCode::F(2)) => Action::Location(1),
        (CTRL, KeyCode::F(1)) => Action::ToggleLeft,
        (CTRL, KeyCode::F(2)) => Action::ToggleRight,
        (CTRL, KeyCode::F(3)) => Action::SetSort(Sort::Name),
        (CTRL, KeyCode::F(4)) => Action::SetSort(Sort::Ext),
        (CTRL, KeyCode::F(5)) => Action::SetSort(Sort::Mtime),
        (CTRL, KeyCode::F(6)) => Action::SetSort(Sort::Size),
        (CTRL, KeyCode::F(7)) => Action::SetSort(Sort::Unsorted),
        (CTRL, KeyCode::F(8)) => Action::SetSort(Sort::Ctime),
        (CTRL, KeyCode::F(9)) => Action::SetSort(Sort::Atime),
        (CTRL, KeyCode::F(11)) => Action::SetSort(Sort::Owner),
        (CTRL, KeyCode::F(12)) => Action::SortMenu,
        (CTRL, KeyCode::Char('o')) => Action::Console,
        (CTRL, KeyCode::Char('p')) => Action::ToggleInactive,
        (CTRL, KeyCode::Char('u')) => Action::SwapPanels,
        (CTRL, KeyCode::Char('r')) => Action::Reread,
        (CTRL, KeyCode::Char('h')) => Action::ToggleHidden,
        (CTRL, KeyCode::Char('b')) => Action::ToggleKeybar,
        (CTRL, KeyCode::Char('l')) => Action::Info,
        (CTRL, KeyCode::Char('q')) => Action::QuickView,
        (CTRL, KeyCode::Char('a')) => Action::Attributes,
        (m, KeyCode::Char('a')) if m == shift_ctrl => Action::SelectAll,
        (CTRL, KeyCode::Char('1')) => Action::SetView(View::Brief),
        (CTRL, KeyCode::Char('2')) => Action::SetView(View::Medium),
        (CTRL, KeyCode::Char('3')) => Action::SetView(View::Full),
        (CTRL, KeyCode::Char('4')) if enhanced => Action::SetView(View::Wide),
        _ => return None,
    })
}

fn draw_top_menu(
    s: &mut screen::Screen,
    titles: &[&str],
    bar: usize,
    entries: &[MenuItem],
    item: usize,
) {
    s.fill(0, 0, s.w, 1, ' ', theme::STATUS);
    let mut x = 2;
    let mut drop_x = 0;
    for (i, title) in titles.iter().enumerate() {
        let text = format!(" {title} ");
        if i == bar {
            drop_x = x;
        }
        let style = if i == bar {
            theme::KEY_NUM
        } else {
            theme::STATUS
        };
        x = s.put(x, 0, &text, style) + 2;
    }
    let name_w = entries.iter().map(|e| str_width(e.0)).max().unwrap_or(0);
    let key_w = entries.iter().map(|e| str_width(e.1)).max().unwrap_or(0);
    let w = (name_w + key_w + 7) as u16;
    let h = entries.len() as u16 + 2;
    let x = drop_x.min(s.w.saturating_sub(w));
    s.frame(x, 1, w, h, true, theme::DIALOG);
    for (i, entry) in entries.iter().enumerate() {
        let style = if i == item {
            theme::DIALOG_FOCUS
        } else {
            theme::DIALOG
        };
        let line = format!(" {}  {} ", fit(entry.0, name_w), fit(entry.1, key_w));
        s.put(x + 1, 2 + i as u16, &fit(&line, w as usize - 2), style);
    }
}

/// Inner width of a box whose size must not follow its text.
fn fixed_box_width(screen_width: u16) -> usize {
    (screen_width as usize).saturating_sub(11).clamp(15, 65)
}

/// Draws the progress box. Its size is fixed: text is cut or padded to it, and a
/// missing target leaves its row blank, so the box never jumps as files change.
fn draw_progress(s: &mut screen::Screen, title: &str, p: &Progress) {
    let width = fixed_box_width(s.w);
    let bar_width = width - 5;
    let percent = if p.bytes_total > 0 {
        (p.bytes_done as u128 * 100 / p.bytes_total as u128).min(100) as usize
    } else if p.items_total > 0 {
        (p.items_done as u128 * 100 / p.items_total as u128).min(100) as usize
    } else {
        0
    };
    let filled = percent * bar_width / 100;
    let bar: String = "█".repeat(filled) + &"░".repeat(bar_width - filled);
    let target = if p.to.as_os_str().is_empty() {
        String::new()
    } else {
        format!("to {}", p.to.display())
    };
    let lines = [
        p.from.display().to_string(),
        target,
        format!("{bar} {percent:>3}%"),
        format!(
            "{} of {} bytes, {} of {} items",
            util::group_digits(p.bytes_done),
            util::group_digits(p.bytes_total),
            p.items_done,
            p.items_total
        ),
        "Esc cancels".to_string(),
    ]
    .map(|line| fit(&fit_left(&line, width), width));
    dialog::draw_message(s, title, &lines, &[], 0, false);
}

fn draw_info(s: &mut screen::Screen, source: &Panel, x: u16, w: u16, h: u16) {
    if w < 12 || h < 3 {
        return;
    }
    s.frame(x, 0, w, h, true, theme::PANEL);
    s.title(x, 0, w, "Information", theme::PANEL);
    let mut lines: Vec<(&str, String)> = Vec::new();
    lines.push(("Folder", util::tilde(&source.path)));
    if let Some(free) = source.free_bytes {
        lines.push(("Free", util::group_digits(free)));
    }
    if let Some(entry) = source.current().filter(|e| !e.is_up) {
        let path = source.entry_path(entry);
        lines.push(("Name", entry.name.clone()));
        lines.push((
            "Mode",
            util::mode_string(entry.mode, entry.is_dir, entry.is_link),
        ));
        lines.push((
            "Owner",
            format!(
                "{}:{}",
                fsops::user_name(entry.uid),
                fsops::group_name(entry.gid)
            ),
        ));
        if !entry.is_dir {
            lines.push(("Size", util::group_digits(entry.size)));
        }
        lines.push(("Modified", util::format_datetime(entry.mtime)));
        lines.push(("Changed", util::format_datetime(entry.ctime)));
        lines.push(("Accessed", util::format_datetime(entry.atime)));
        if entry.is_link {
            if let Ok(target) = fs::read_link(&path) {
                lines.push(("Link to", target.display().to_string()));
            }
        }
    }
    let room = (w as usize).saturating_sub(13);
    for (i, (name, value)) in lines.iter().enumerate() {
        let y = 1 + i as u16;
        if y + 1 >= h {
            break;
        }
        s.put(x + 2, y, &fit(name, 9), theme::PANEL_HEADER);
        s.put(x + 11, y, &fit_left(value, room), theme::PANEL);
    }
}

fn draw_quick_view(s: &mut screen::Screen, source: &Panel, x: u16, w: u16, h: u16) {
    if w < 12 || h < 3 {
        return;
    }
    s.frame(x, 0, w, h, true, theme::PANEL);
    s.title(x, 0, w, "Quick view", theme::PANEL);
    let Some(entry) = source.current().filter(|e| !e.is_up && !e.is_dir) else {
        return;
    };
    let path = source.entry_path(entry);
    let meta = fs::metadata(&path);
    if !meta.is_ok_and(|m| m.is_file()) {
        return;
    }
    let mut head = vec![0u8; 64 * 1024];
    let filled = fs::File::open(&path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    head.truncate(filled);
    let text = String::from_utf8_lossy(&head);
    let width = w as usize - 2;
    for (i, line) in text.split('\n').enumerate() {
        let y = 1 + i as u16;
        if y + 1 >= h {
            break;
        }
        let clean: String = line
            .chars()
            .map(|c| {
                if c == '\t' {
                    ' '
                } else {
                    crate::viewer::visible_char(c)
                }
            })
            .collect();
        s.put(x + 1, y, &fit(&clean, width), theme::PANEL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefilled_attribute_values_are_not_changes() {
        assert!(!field_changed("0755", "0755"));
        assert!(!field_changed(" 0755 ", "0755"));
        assert!(!field_changed("", "0755"));
        assert!(field_changed("0700", "0755"));
        assert!(field_changed("0700", ""));
    }

    #[test]
    fn quoting_is_safe_for_bash() {
        assert_eq!(shell_quote("plain.txt"), "plain.txt");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("$(rm -rf x)"), "'$(rm -rf x)'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn file_operation_keys_match_far() {
        let key = |mods, code| key_action(Key { code, mods }, false);
        assert_eq!(key(NONE, KeyCode::F(5)), Some(Action::Copy));
        assert_eq!(key(SHIFT, KeyCode::F(6)), Some(Action::RenameHere));
        assert_eq!(key(ALT, KeyCode::F(7)), Some(Action::FindFiles));
        assert_eq!(key(CTRL, KeyCode::Char('o')), Some(Action::Console));
        assert_eq!(key(CTRL, KeyCode::Char('p')), Some(Action::ToggleInactive));
        assert_eq!(key(CTRL, KeyCode::F(6)), Some(Action::SetSort(Sort::Size)));
        assert_eq!(key(NONE, KeyCode::Char('x')), None);
    }

    #[test]
    fn every_menu_entry_has_a_label_and_key() {
        for entry in panel_menu()
            .iter()
            .chain(&files_menu())
            .chain(&commands_menu())
        {
            assert!(!entry.0.is_empty());
            assert!(!entry.1.is_empty());
        }
    }

    #[test]
    fn every_key_bar_label_is_a_bound_key() {
        let cases = [
            (NONE, &PANEL_KEYS.plain),
            (SHIFT, &PANEL_KEYS.shift),
            (ALT, &PANEL_KEYS.alt),
            (CTRL, &PANEL_KEYS.ctrl),
        ];
        for (mods, labels) in cases {
            for (i, label) in labels.iter().enumerate() {
                let code = KeyCode::F(i as u8 + 1);
                // F9 opens the menu directly in `on_key`.
                let bound =
                    key_action(Key { code, mods }, false).is_some() || (mods == NONE && i == 8);
                assert_eq!(!label.is_empty(), bound, "{mods} F{} {label:?}", i + 1);
            }
        }
    }

    /// The rectangle a dialog occupies, found from its frame.
    fn box_of(s: &screen::Screen) -> (u16, u16, u16, u16) {
        let mut corners = (0, 0, 0, 0);
        for y in 0..s.h {
            for x in 0..s.w {
                match s.char_at(x, y) {
                    '╔' => (corners.0, corners.1) = (x, y),
                    '╝' => (corners.2, corners.3) = (x, y),
                    _ => {}
                }
            }
        }
        corners
    }

    #[test]
    fn progress_box_keeps_its_size_as_names_change() {
        let draw = |p: &Progress| {
            let mut s = screen::Screen::new(100, 30);
            draw_progress(&mut s, "Copy", p);
            box_of(&s)
        };
        let first = draw(&Progress::default());
        let long = "/a/very/long/path/".repeat(20);
        for p in [
            Progress {
                from: "a".into(),
                to: "b".into(),
                ..Default::default()
            },
            Progress {
                from: long.clone().into(),
                to: long.clone().into(),
                bytes_done: u64::MAX / 2,
                bytes_total: u64::MAX,
                items_done: 1_000_000,
                items_total: 2_000_000,
            },
            Progress {
                from: "deleting/without/a/target".into(),
                ..Default::default()
            },
        ] {
            assert_eq!(draw(&p), first, "{p:?}");
        }
    }

    #[test]
    fn progress_box_fits_small_screens() {
        for w in [20, 30, 40, 80] {
            let mut s = screen::Screen::new(w, 12);
            draw_progress(&mut s, "Copy", &Progress::default());
            let (left, _, right, _) = box_of(&s);
            assert!(left < right && right < w, "width {w}: {left}..{right}");
        }
    }

    #[test]
    fn an_unedited_name_is_taken_literally() {
        assert_eq!(literal_if_unedited(true, "~".into(), "~"), "./~");
        assert_eq!(literal_if_unedited(true, "~/x".into(), "~"), "~/x");
        assert_eq!(literal_if_unedited(false, "~".into(), "~"), "~");
    }

    #[test]
    fn only_a_plain_exit_command_ends_the_program() {
        for yes in ["exit", "  exit  ", "exit 0", "exit 3"] {
            assert!(is_exit_command(yes), "{yes}");
        }
        for no in [
            "",
            "exit; ls",
            "exit now",
            "exit 1 2",
            "exit_tool",
            "(exit 1)",
            "ls exit",
        ] {
            assert!(!is_exit_command(no), "{no}");
        }
    }

    #[test]
    fn choices_are_laid_out_in_columns() {
        let names: Vec<String> = ["aa", "bb", "cc"].map(String::from).to_vec();
        assert_eq!(choice_table(&names, 8), "aa  bb\r\ncc\r\n");
        assert_eq!(choice_table(&names, 1), "aa\r\nbb\r\ncc\r\n");
    }

    #[test]
    fn long_choice_lists_are_cut_and_control_characters_replaced() {
        let many: Vec<String> = (0..500).map(|i| format!("n{i}")).collect();
        assert!(choice_table(&many, 80).ends_with("…and 300 more\r\n"));
        assert!(!choice_table(&["a\x1b[2J".to_string()], 80).contains('\x1b'));
    }

    #[test]
    fn progress_handles_zero_totals() {
        let mut s = screen::Screen::new(80, 24);
        draw_progress(&mut s, "Copy", &Progress::default());
    }

    #[test]
    fn side_panels_and_progress_are_safe_at_every_size() {
        let source = Panel::new(std::env::temp_dir());
        for w in 1..50u16 {
            for h in 1..14u16 {
                let mut s = screen::Screen::new(w, h);
                draw_info(&mut s, &source, 0, w, h);
                draw_quick_view(&mut s, &source, 0, w, h);
                draw_progress(&mut s, "Copy", &Progress::default());
            }
        }
    }

    #[test]
    fn top_menu_is_safe_at_every_size() {
        let entries = commands_menu();
        for w in 1..50u16 {
            for h in 1..14u16 {
                let mut s = screen::Screen::new(w, h);
                draw_top_menu(
                    &mut s,
                    &["Left", "Files", "Commands", "Right"],
                    2,
                    &entries,
                    3,
                );
            }
        }
    }

    #[test]
    fn every_key_action_in_the_menus_has_its_key() {
        // A menu entry that names one F key or Ctrl key must be bound to it.
        for (name, key, action) in panel_menu()
            .into_iter()
            .chain(files_menu())
            .chain(commands_menu())
        {
            let parsed = match key {
                "F1" => Some((NONE, KeyCode::F(1))),
                "F3" => Some((NONE, KeyCode::F(3))),
                "F5" => Some((NONE, KeyCode::F(5))),
                "F6" => Some((NONE, KeyCode::F(6))),
                "F7" => Some((NONE, KeyCode::F(7))),
                "F10" => Some((NONE, KeyCode::F(10))),
                "Alt+F7" => Some((ALT, KeyCode::F(7))),
                "Alt+F8" => Some((ALT, KeyCode::F(8))),
                "Ctrl+O" => Some((CTRL, KeyCode::Char('o'))),
                "Ctrl+U" => Some((CTRL, KeyCode::Char('u'))),
                _ => None,
            };
            if let Some((mods, code)) = parsed {
                assert_eq!(
                    key_action(Key { code, mods }, false),
                    Some(action),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn cancelling_keys() {
        let key = |code, mods| Key { code, mods };
        assert!(cancels(key(KeyCode::Esc, NONE)));
        assert!(cancels(key(KeyCode::Char('c'), CTRL)));
        assert!(!cancels(key(KeyCode::Char('c'), NONE)));
        assert!(!cancels(key(KeyCode::Char('c'), ALT)));
        assert!(!cancels(key(KeyCode::Enter, NONE)));
    }

    #[test]
    fn far_about_names_the_version_and_libraries() {
        assert!(is_about_command("far:about"));
        assert!(is_about_command("  far:about "));
        assert!(!is_about_command("far:about now"));
        assert!(!is_about_command("echo far:about"));
        let lines = about_lines();
        assert!(lines[0].starts_with(&format!("far_linux {}", env!("CARGO_PKG_VERSION"))));
        assert!(lines.iter().any(|l| l.starts_with("SQLite 3.")));
        for lib in ["crossterm", "syntect", "rusqlite", "zip"] {
            assert!(lines.iter().any(|l| l.contains(lib)), "{lib}");
        }
        let all = lines.join(", ");
        assert_eq!(all.matches("fancy-regex ").count(), 1, "{all}");
    }

    #[test]
    fn attribute_boxes_follow_the_selected_modes() {
        let one = mode_states([0o4755].into_iter());
        assert_eq!(mode_text(&one), "4755");
        let mixed = mode_states([0o644, 0o600].into_iter());
        assert_eq!(mode_text(&mixed), "06??");
        assert_eq!(mixed[6], None, "group read differs");
        assert_eq!(mixed[7], Some(false), "group write is clear in both");
        assert_eq!(mode_text(&mode_states(std::iter::empty())), "????");
    }

    #[test]
    fn octal_text_reads_as_boxes() {
        let initial = mode_states([0o644, 0o600].into_iter());
        assert_eq!(parse_mode_states("", &initial), Some(initial));
        let typed = parse_mode_states("755", &initial).unwrap();
        assert_eq!(mode_text(&typed), "0755");
        let kept = parse_mode_states("07??", &initial).unwrap();
        assert_eq!(mode_text(&kept), "07??");
        for bad in ["8", "75", "07555", "x44"] {
            assert_eq!(parse_mode_states(bad, &initial), None, "{bad}");
        }
    }

    #[test]
    fn only_changed_boxes_are_applied() {
        let initial = mode_states([0o644, 0o600].into_iter());
        assert_eq!(mode_change(&initial, &initial), None);
        let mut states = initial;
        states[5] = Some(true); // owner execute
        states[6] = Some(false); // group read, which differed
        let change = mode_change(&initial, &states).unwrap();
        assert_eq!((change.set, change.clear), (0o100, 0o040));
        assert_eq!(change.apply(0o644), 0o704);
        assert_eq!(change.apply(0o600), 0o700);
        // Back to [?] is no change.
        let mut back = states;
        back[6] = None;
        assert_eq!(mode_change(&initial, &back).unwrap().clear, 0);
    }

    #[test]
    fn typing_a_mode_ticks_the_boxes_and_ticking_rewrites_it() {
        let initial = mode_states([0o644].into_iter());
        let row = |i: usize| initial[i * 3..i * 3 + 3].to_vec();
        let names = ["Read", "Write", "Execute"];
        let mut fields = vec![
            Field::Label(String::new()),
            Field::text("", &mode_text(&initial)),
            Field::boxes("Owner", &names, &row(1), false),
            Field::boxes("Group", &names, &row(2), false),
            Field::boxes("Others", &names, &row(3), false),
            Field::boxes("Special", &names, &row(0), false),
        ];
        if let Field::Text { edit, .. } = &mut fields[1] {
            edit.set("75");
        }
        sync_mode_fields(&mut fields, 1, &initial);
        assert_eq!(mode_text(&boxes_states(&fields)), "0644", "not yet a mode");
        if let Field::Text { edit, .. } = &mut fields[1] {
            edit.set("751");
        }
        sync_mode_fields(&mut fields, 1, &initial);
        assert_eq!(mode_text(&boxes_states(&fields)), "0751");
        if let Field::Boxes { states, .. } = &mut fields[4] {
            states[1] = Some(true);
        }
        sync_mode_fields(&mut fields, 4, &initial);
        assert_eq!(form_text(&fields), "0753");
    }

    fn form_text(fields: &[Field]) -> String {
        match &fields[1] {
            Field::Text { edit, .. } => edit.text(),
            _ => String::new(),
        }
    }
}
