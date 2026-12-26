# Conversation view

## Threads

- A thread opens beside the conversation or as a pop-up (`Settings::thread_view`).
- The main list orders starters by creation time. A reply changes the footer, not the starter's position.
- The footer and the thread divider count all replies, including older ones outside the preview. Opening a partial thread asks for the full history once and keeps the preview visible. If it fails, reopen the thread to try again.
- When earlier messages arrive, each list keeps its place by message id.
- The window root draws the pop-up (`RootView::thread_popup`) so it centers on the window and sits under menus and pickers.
- `ConversationView::keyed` puts the composers' keys on the pop-up, since it is outside the conversation's element.
- Modals that follow the window's size use `conversation::modal_size`.

## Selectable message text

- Each drawn run (body, list item, quote, code block, system line) is a window text-selection participant (`selectable.rs`). Drag selects a range; Cmd+C / Ctrl+C copies it. More → Copy Text still copies the whole message.
- The kit's `SelectableText` cannot carry links or the app's font runs, so the participant wraps the existing `StyledText` / `InteractiveText` and reports that layout.
- Copy drops only the U+202F pads inserted around mentions, and restores a custom emoji's shortcode in place of its em-space slot. A U+202F that was already in the message, quote, or code stays.
- A click on a link or mention still opens its target. A click on a quote still goes to the quoted message.

## Title menu and info panel

- The title (header avatar and name, IRC buffer name) opens `menu::title_items` in the window's one menu, in order:
  1. Search in this chat (`Store::search_in`)
  2. People entries `info_logic::people_entries` allows
  3. The row menu's own builders (never copies)
  4. History switch
  5. Link (`gchat_core::conversation_link`)
  6. Closing items
- `Store::info` holds the open conversation's `Event::Info` only. `Command::LoadInfo` goes as it opens (and as the menu opens with nothing known); dropped when another view takes its place. Until known, dependent entries are absent.
- Info panel (`conversation_info.rs`, drawn by the window root, `modal_open` while open) writes only through `Store::write_info`, which queues each ask in order.
- Every `LoadInfo` and write is answered by one `Event::Info`, so a control waits for its own answer (`OpenInfo::waiting`). An `Event::Error` while a write waits is the panel's to show.
- Adding people reuses the New chat picker (`new_chat::Purpose::Add`, opened anywhere via `new_chat::show`).
- Menu offers, members filter, and what Save sends: `info_logic.rs`.

## Read receipts

- `Store::receipts` holds the open conversation's `Event::ReadReceipts` only.
- An event for it replaces them; only a change reaches `ConversationView::set_readers`, which keeps none while the conversation has receipts off.
- The next view that is not that conversation drops them, because the core sends them again whenever one opens.
- Placement (`message::Readers` over `receipt_logic::place`): each avatar on the newest message, separately per main list and thread panel list, sent at or before the person's read time.
  - System lines, messages still going out, and failed ones are never the last read.
  - A person's own messages count.

Geometry (the list measures a row once, so receipts take no part in row layout):

| Item | Value |
|---|---|
| Free room right of every message column, read or not | `READER_INSET` (8 px), every style, both lists |
| Row padding | 16 px; room for one avatar 4 px past the part, 2 px short of the row edge |
| Holder | `read_mark`, as wide as the part (the column in IRC style, so avatars sit at line end) |
| Part | text bubble, else last attachment, else last card; never reactions or the thread footer |
| Avatars (`readers_group`) | 16 px, 1 px ring in the page color, at most four, then `+N` muted on top; tooltip names them |
| Stacking | nearest at the bottom, later ones overlap above; absolutely placed past the holder's right edge, bottom to bottom, growing upward, never over the part (right-aligned own bubbles included) |

- Nothing between the avatars and the list may clip (`overflow_hidden`).

## New line

- A conversation opened unread shows a "New" rule ("New · mentions you") above the first message of someone else sent after its read time.
- `ConversationView` keeps that time from the `Group` it is made with (`read_at_open`), since opening marks it read.
- Placement (`receipt_logic::new_line`):
  - The user's own messages move the read time on.
  - A reply the main list does not show stands for its thread's row.
  - Unread with nothing past its read time (marked unread by hand): above the newest message of someone else, only once the core's latest messages have come.
- The main list opens scrolled to it. Once placed it is kept by message id and does not move as messages come.
- The thread panel places its own when it opens; sending a message takes both away.
- The row under it starts a run; the list measures that row again when the line comes or goes (`MessageList::set_new_line`).

## Mark as unread

- Entry points: a message's More menu (`Act::MarkUnread`, any message not still going out); the title and row menus (from the newest message of someone else).
- `ConversationView::mark_unread` sends `Command::MarkUnread` and moves both lists' New line above that message at once (`receipt_logic::marked_line`), with `read_at_open` just before it.
- The view holds the mark (`marked_unread`) until the user sends there (marks read) or marks it read from the menu. Meanwhile the store sends no `MarkRead` for arriving messages.
- Leaving drops the view and the mark; opening again marks it read.

## New replies and the "N new" pill

- A thread starter's footer says how many replies are new (`3 replies · 2 new`, `ThreadInfo::new`, `receipt_logic::new_replies`).
- Google's unread reply count survives opening the conversation. Replies received after that count add to it. Without a count, replies from others since the conversation's read time count as new.
- Opening a thread clears its count. Local reads and the user's own replies keep earlier replies from counting again.
- A message of someone else arriving at the end while the main list is scrolled up (`MessageList::at_end`, asked before the rows change) counts in `LoadState::unseen`; the pill says `N new messages`.
- A click goes to the end; reaching the end or sending clears it.
- The pill is also Jump to latest around a search hit; it lies over the list so it moves neither list nor composer.
- Each `MessageList` redraws every minute for its rows' times.

## Custom emoji

- Custom emoji keep their place in message text and reactions while the picture loads. Hover over one to see its shortcode. Find and Copy use the shortcode.

## Scroll handler and hover toolbar

- `check_scroll` (deferred from the scroll handler) reads `MessageList::at_top` / `at_end` and asks for older history at the top, newer history at the end of a window around a search hit, and clears the pill at the end.
- The main list and thread panel give the scrollbar the same virtual list that draws the messages. Until a row is measured, it counts as one short message. A thumb drag pages on release so that older rows don't move the target during the drag.
- A message's hover toolbar follows the row under the pointer: a row reports `Act::Hover` / `Act::Unhover`.
- `Act::Unhover` also fires when the list scrolls a row from under a still pointer; GPUI reports that once the scroll rests.
- The toolbar goes unless the pointer went onto the toolbar or onto another message.

## Composer drafts

- `drafts.rs`: each conversation's and thread's composer keeps unsent text, chips included (`completion::draft_chips`, `draft_content`), in the `drafts::Shared` the store hands every `ConversationView`.
- Every change goes in (`ConversationView::save_draft`); an empty composer removes its draft. A view shows its draft as it opens, caret at the end (`show_draft`).
- Editing a message is no draft: nothing goes in while editing; the draft comes back when the edit is sent or dropped.
- The store sends the whole set to the core (`Command::SaveDrafts`, `drafts.json` in `config_dir`) one second after the last change and on quit.
- The core answers the set on disk once at start (`Event::Drafts`), which fills only composers still empty.
- Rows in Home, Messages, and Rail lead the preview with "Draft:" while holding one and not open. Google Chat sidebar and IRC rows have no preview line, so no mark.
- Pending files are not kept.

## Formatting

- Bar above the composer (toggle at its right; `Settings::show_format_bar`) and keys `Cmd+B`, `Cmd+I`, `Shift+Cmd+X`, `Shift+Cmd+8` (Ctrl off macOS).
- Writes Google Chat's own markup into the draft; the core turns markers into formatting on send, because the kit's `Textarea` cannot show styled text.

| Format | Markup |
|---|---|
| Bold | `*bold*` |
| Italic | `_italic_` |
| Strike | `~strike~` |
| Code | `` `code` `` |
| Bullets | `- ` |
| Code block | three backticks around it |

- Logic: `format_logic.rs`. `conversation.rs` applies range edits (`set_selected_range`, then `replace`), never `set_value` / `replace_all`, so chips stay and undo keeps history.
- The kit applies one range per edit, so a two-place format (a marker pair) takes one `Cmd+Z` each.
- Keys are bound in the kit's `Input` context in `keys.rs`; they act on the composer with the keyboard, bar shown or not.
- Shift+8 arrives as the key `*` with shift folded in, so the binding is `secondary-*`.
