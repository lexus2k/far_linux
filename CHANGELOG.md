# Changelog

## Unreleased

## 0.9.0 - 2026-12-24

### Added

- Rar, iso, cab, deb, rpm, cpio, wim, msi, dmg, lzh, arj, squashfs, xar, chm
  and single compressed files such as `.gz` open as read-only archives through
  7-Zip, as Far's ArcLite opens them. `7zz` is preferred over p7zip's `7z`,
  because it unpacks rar. `Ctrl+PgDn` also opens `.docx`, `.odt`, `.epub` and
  other documents that are zip archives inside.

### Changed

- `F5` and `F6` with an archive on the other panel show the usual Copy and
  Rename or move dialog, with the archive's path as the target. Left
  unchanged, it adds to the archive as before, and a folder typed after the
  archive's path adds into that folder; any other path copies or moves there,
  and a bare name copies beside the file under that name. Before, a confirmation offered no way to change the target.

### Fixed

- Zip entries compressed with LZMA, bzip2 or Deflate64 are extracted with
  7-Zip instead of failing with "compression method not supported".
- Testing a zip that holds LZMA, bzip2 or Deflate64 entries uses 7-Zip, so
  `F6` into such an archive removes its sources again.
- Create archive no longer takes a name such as `logs.gz` for a read-only
  type.
- A tar made with `tar czf x.tgz .` no longer reports its `./` entry as an
  unsafe name on every extraction.
- 7z extraction counts every item instead of one per top folder, and names
  each file to 7-Zip and unpacks links last, so a hostile archive cannot
  write through a link it contains, and setuid bits are dropped.

## 0.8.0 - 2026-11-24

### Added

- File associations, as Far's `F9`, Commands, File associations: commands for
  `Enter`, `Ctrl+PgDn`, `F3`, `Alt+F3`, `F4` and `Alt+F4` on files that match
  a mask, with Far's special symbols such as `!.!`, a menu when several match,
  and Far's list and edit dialogs. They are saved to
  `~/.config/far_linux/associations.ini`.
- `Alt+F3` and `Alt+F4` run `$PAGER`, or `$VISUAL` then `$EDITOR`, when no
  association applies, and `Ctrl+Shift+F3`, `Ctrl+Shift+F4` and
  `Ctrl+Shift+PgDn` ignore associations, as in Far.
- File associations work inside archives too. The command gets an unpacked
  copy, kept until far quits, which is offered back to the archive when it
  changes while the archive is not shown. Changes that cannot be put back
  are kept on disk.

### Fixed

- `F4` inside an archive keeps the edited file, and says where, when putting
  it back into the archive fails or is cancelled, instead of deleting it.

## 0.7.0 - 2026-11-23

### Changed

- `F6` between the viewer and the editor keeps the line at the top of the
  screen, as Far does, instead of starting at the top of the file. The editor
  puts the cursor on that line. This works for archive entries from the viewer
  too, and after `Shift+F2` Save As `F6` views the file under its new name.

## 0.6.0 - 2026-11-19

### Added

- The command line lists matching earlier commands while you type, on the
  panels and on the `Ctrl+O` console, as Far's AutoComplete does, with
  commands from `PATH`, files, folders and variables completing the last
  word. `Ctrl+Space` opens the list, and `Ctrl+End` completes from the
  command history.

## 0.5.1 - 2026-11-19

### Changed

- `Alt+F7` with text to find in an archive extracts up to 512 MiB of files at
  a time instead of 64 MiB, so a compressed archive is read fewer times.
- Leaving the editor with unsaved changes asks in a red warning box, as Far
  does, instead of a blue one.
- Errors from commands no longer start with `far: line 15:`. An unknown
  command prints `name: command not found`, or Ubuntu's package suggestions
  where `command-not-found` is installed, and other errors read
  `bash: line 1: ...`, as from `bash -c`.

## 0.3.0 - 2026-11-09

### Added

- The viewer shows UTF-16 files, little and big endian, as text, recognised by
  their byte order mark. Lines, scrolling and search work in whole characters,
  and `Shift+F8` offers UTF-16LE and UTF-16BE for any file.
- The editor opens UTF-16 files, little and big endian, by their byte order mark,
  and saves them back as UTF-16 with the mark, byte for byte when unchanged.
  `Shift+F8` offers UTF-16LE and UTF-16BE for any file; `F8` cycles UTF-8 and
  the single-byte encodings, and from UTF-16 goes to UTF-8.
- `Shift+F1` can split a new archive into volumes, as ArcLite's Split into
  volumes does: `name.zip.001`, `.002` and on, of a size given in bytes or
  with K, M or G. `Enter` on a `.001` file opens the joined volumes, read-only,
  and `Shift+F2` and `Shift+F3` extract and test them.
- Archives inside archives open with `Enter` or `Ctrl+PgDn`, from a temporary
  copy made by the usual safe extraction, to any depth. `..` at the top goes
  back to the outer archive. They are read-only: `F4`, `F6`, `F7`, `F8` and
  copying into them say so, as a change to the copy would be lost.
- Text boxes with a history, such as Find file's mask and text, the copy target
  and the archive name, show matching earlier entries under the box while
  typing, as Far's AutoComplete does. `Down` and `Up` choose, `Enter` takes
  one without closing the dialog, `Esc` closes the list, `Shift+Del` removes
  an entry, and `Ctrl+End` completes from the first match.
- `Ctrl+A` has checkboxes for each permission bit next to the octal box, as in
  Midnight Commander, kept in step with it. As in Far, a box shows `[?]` where
  the selected items differ, and only the bits changed are applied to each item,
  also for a folder's contents. The octal box takes `?` for a digit to keep.
- `far:about` and F9, Commands, Version information show the version, the
  architecture and the libraries in use, as Far's `far:about` does. The version
  is also printed on the console at start, where `Ctrl+O` shows it.
- Ubuntu packages for amd64 and arm64, built and published as a GitHub release
  by a workflow started by hand.
- The editor colours source code by the file's name or `#!` line, using the
  `syntect` grammars and the colours of Colorer's default console scheme.
- Text files and logs get the colours of Colorer's text type: numbers, dates,
  times, addresses, strings and symbols. Android logcat lines also show their
  level and tag in a colour for the level.
- The key bar shows Far's Shift, Alt and Ctrl labels while the key is held, in
  panels, the viewer and the editor. This needs Windows Terminal's input mode.
- `Tab` completes file and command names on the `Ctrl+O` console.
- Typing `exit` on the command line or the console ends far.
- Far's default highlight groups: hidden files, archives and temporary files have
  their own colours, also under the cursor. Added groups colour images, media,
  documents and source code.
- Highlight groups are kept in `~/.config/far_linux/highlight.ini`, with Far's masks
  and colours for normal, cursor and selected names. `F9`, Commands, Files
  highlighting opens it.
- `Ctrl+C` clears the command line, starts a new prompt on the console, and cancels
  a running operation.
- Deleting a folder with something in it asks first, with `Delete`, `All`, `Skip`,
  `Skip all` and `Cancel`, as Far does. A permanent delete asks the same about
  read-only files.
- Archives: zip, tar, tar.gz, tar.bz2, tar.xz and 7z. Enter or `Ctrl+PgDn` opens
  one like a folder. `Shift+F1` adds, `Shift+F2` extracts and `Shift+F3` tests.
  Inside an archive, `F3` and `F4` work on a temporary copy, `F5` and `F6`
  extract, and `F7` and `F8` change it. With an archive on the other panel, `F5`
  and `F6` add to it.
- History in a SQLite file, kept between runs: commands, folders, viewed and
  edited files, search and replace text, search options, masks and targets.
  `Ctrl+Up` and `Ctrl+Down` open the list in dialogs that support it, with `Ins`
  to lock, `Shift+Del` to remove and `Del` to clear.
- Editor search and replace as in Far 3: case sensitive, whole words, fuzzy,
  regular expressions, preserve style, Word and Selection buttons, find or
  replace previous, and a list of all matches. `Shift+F7` and `Alt+F7` continue
  the last search or replace.
- Editor keys from Far 3, including bookmarks, `Ctrl+Q`, `Alt+I`, `Alt+U`,
  `Ctrl+L`, `Shift+Enter`, `Ctrl+F` and F1 help. Go to accepts relative,
  percent and hex values.
- Viewer keys from Far 3, including word wrap, dump mode, bytes per row, next
  and previous file, bookmarks and position undo. The search dialog has the same
  options as the editor's, plus hex.
- `far --keys` shows which keys a terminal delivers.
- Two file panels with sorting, column views, selection and quick search.
- File operations with progress, cancel, overwrite and error prompts: copy,
  move, rename, trash, permanent delete, make folder, links, permissions and
  owner, find files and folder size.
- Console on `Ctrl+O`, with `cd` and exported variables kept between commands.
- Viewer for files of any size, with wrap, hex, search and encodings.
- Editor with undo, stream and vertical blocks, search and replace, and
  encoding and line ending preservation.

### Changed

- `Enter` runs only programs and `#!` scripts with an execute bit. Other files,
  including every file on a Windows drive, open in the application registered
  for their type, through `wslview` or Explorer on WSL and `xdg-open` on a
  desktop, and in the viewer when there is neither. `Shift+Enter` opens the file
  or folder that way too.
- `Shift+F1` opens Create archive laid out as ArcLite's: archive path with
  Append extension, the archivers as radio buttons, compression level from
  Store to Ultra, Split into volumes with the size beside it, and Delete files
  after archiving. Choosing an archiver changes the extension, and the
  archiver, level and volume size are remembered.
- `Alt+F7` shows its results as Far's Find file window does, filling while the
  search runs: files under a line for their folder, with date, size and mode,
  a status line, and New search, Go to, View, Stop and Cancel. `F3` and `F4`
  view or edit a found file while the search goes on.
- `F3` on a folder shows its size in the panel instead of a dialog, as in Far. On
  `..` it counts the current folder, and it counts all selected folders.
- Colours no longer depend on the terminal's scheme where 256 colours exist, so
  selected names and column titles are really yellow and executables bright green.
- The progress box of file operations keeps one size.
- `Shift+F8` deletes the item under the cursor to the trash, as in Far 3. Only
  `Shift+Del` skips the trash.
- Editor `F4` quits, and `Shift+Enter` inserts the panel's file name. Viewer
  Left and Right move one column, and Space continues the search.

### Fixed

- The viewer no longer shows the CR of CRLF line endings as `·` at the end of
  each line.
- Sizes show as Far shows them: plain digits when they fit, otherwise scaled
  with a space before the unit, such as `1385 K` or `90 M`. The line under the
  files showed `111 943`, split into groups, and the size column `1385K`.
- Opening a folder is faster. Large folders are read on several threads, which
  matters on Windows drives under WSL, where each file's details take about a
  millisecond: `/mnt/c/Windows/System32` opens in 1.1 s instead of 5.2 s. The
  history database no longer waits for the disk on each change of folder,
  which took about 8 ms.
- A recursive permission change that takes away a folder's own read or
  execute bit no longer stops at that folder: bits are added before its
  contents are changed and removed after.
- `Alt+F7` in an open archive searches the archive, from the folder shown down,
  as Far does in plugin panels, rather than the folder holding the archive. A
  found entry opens in the archive panel. Text is searched in scratch copies
  made by the usual safe extraction.
- Pasting in Windows Terminal keeps line ends. A paste can arrive as key events,
  with a line feed as Ctrl+Enter, or as plain text with its line ends as key
  events. Both lost them, and the second put the key events in the text.
- `far --keys` shows pasted text, as it now turns on bracketed paste.
- `Ctrl+Enter` and `Ctrl+J` start a new line in the editor, as ConPTY can deliver
  a pasted line feed as these keys.
- A paste that stalls is waited for longer, and its late rest is still taken as
  pasted text rather than keys, so its line ends cannot run commands. Control
  characters such as Esc pressed during a paste are left out of it.
- Saving through a dangling symbolic link writes to its target instead of replacing
  the link.
- A failed Save As keeps the original path, so `F2` still saves to the old file.
- `Shift+F5` and `Shift+F6` on a file literally named `~` stay in the folder instead
  of going to the home folder.
- Copying with "contents of symbolic links" stops at a link back to a folder being
  copied.
- A symbolic link copied or moved onto the file it points to destroyed the file.
- A failed in-place save lost the original. The old contents now go back.
- Any failure to create the temporary file, such as a full disk, fell through to
  an in-place save. Only a permission error does now.
- Saving changed the file's group and silently replaced read-only files.
- "Apply to folder contents" applied prefilled values to every item.
- `Shift+F5` and `Shift+F6` with an unedited non-UTF-8 name renamed the file.
- A move across file systems removed the source before syncing the copy.
- Copies and saves kept setuid and setgid bits.
- Folder and command names could send escape codes to the console.
- Crashes: enlarging the terminal with a scrolled menu open, menus on very
  narrow terminals, non-UTF-8 command line arguments, and `F8` in the editor
  after the file was deleted.
- The trash ignored `XDG_DATA_HOME`.

