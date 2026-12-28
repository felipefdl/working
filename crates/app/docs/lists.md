# Conversation lists, sidebar, IRC, sections

## Layouts

| Layout | List | View buttons |
|---|---|---|
| Google Chat | sidebar sections (`sidebar.rs`) | a sidebar row |
| Messages | `conv_list.rs`, chips header | a Chats header button |
| Rail | `conv_list.rs`, Rail tabs | a rail button / pane |
| IRC (`Layout::Irc`) | `conv_list.rs`, one monospaced line a conversation | first rows of the buffer list |

- Mentions and Starred buttons follow `Settings::show_mentions` / `show_starred`, copied into the `Store` by `sync_settings` so sidebar items and rail tabs rebuild.
- A switch hides only the button: an open Mentions or Starred view stays open, and the other ways in keep working.
- "View buttons" in Layout keeps only Mentions and Starred.
- In the Google Chat sidebar, a pin appears when you hover over a conversation or focus its row with the keyboard. Mute icons and unread marks stay visible.
- Hold Command on macOS or Ctrl on Linux and Windows to see shortcuts. A conversation's shortcut takes the place of its pin while the key is down.

## IRC layout

- The same `Store::list`, grouped by kind (`Kind::buffer_rank`).
- One-line header: the filter in use; its menu holds the filters, Unread only, the two orders, then New chat.
- Row indexes: the view rows (Mentions, Starred, Calendar, Meet, Mail) first, then `Store::list`'s.
- `conversation.rs` adds the one-line title bar and, for spaces, the nick list from `Command::LoadMembers`.
- The IRC message style (`MessageStyle::Irc`, `message::irc_row`) is separate from the layout and works in any of them; it reuses the other styles' builders for everything under the text.

## Unread filter

- One filter for every layout: `Store::unread_only` narrows whatever `Store::pane` lists; picking a pane never turns it off.
- Entry points: Unread switch of Home and the Rail, the toggle right of the Messages chips, Unread only in the IRC filter menu.
- The Google Chat sidebar has its own filter per section instead: a switch on each header but Shortcuts', shown on hover while off and always while on (`Store::toggle_section_unread`). It keeps the section's unread conversations and the open one, pinned or not, drops the Show all row, and says when nothing is unread. Turning it on unfolds the section.
- `Store::pane` always fits the layout (`Pane::fits`): a section, Mentions, and Starred are panes of the Rail only. `sync_settings` goes back to All when a layout change leaves one.

Where unread shows per filter:

| Place | Mark |
|---|---|
| Rail tab | count |
| Google Chat section header | count of marked rows while collapsed (`Store::section_notified`) |
| IRC filter menu | count |
| Messages header chip / Unread toggle | dot over its corner, so nothing moves (`Store::pane_unread`) |
| Messages header Mail button | count (the only count there) |

## Messages header and narrow columns

- Header: view buttons together after the title; New chat set apart, filled, at the trailing edge.
- A list column narrower than `TITLE_MIN_WIDTH` (`conv_list::is_narrow`) is drawn for its width:
  - Messages header shows IRC's one-line filter instead of chips and the two buttons, in the interface font, so it never wraps.
  - Rail list header keeps its title beside the two small buttons of the Messages chip row (`ConvList::filter_buttons`, no count: Rail tabs carry it) instead of Sort and the labeled switch.
  - Messages and Rail rows are stacked (`RowMarks::stacked` in `home.rs`): name beside time, preview beside marks.
- The one-line filter's menu opens under the line, whose bounds a `canvas` child records as it paints; other menus open at the pointer.

## Unread display

- Read unread only through `store::shows_unread` / `store::shows_mention` (from `Group::mentioned`), never `Group::unread`.
- A muted conversation reads as unread (bold, marked, counted, kept by Unread) only once it mentions the user, as the web app does.
- Rows end with `ui::mark_slot`: one slot size for "@", the dot, or nothing. Muted conversations carry `ui::muted_mark` in every layout.
  - Every list but the Google Chat sidebar marks whatever shows as unread (`store::list_mark`): "@" for any mention, else the dot.
  - The Google Chat sidebar marks, and its collapsed section headers count, only what the notification setting lets through (`store::notified_mark`, from `Group::unread_kinds`). The other unread rows stay bold and in the Unread filter.
    - A mention under any setting, None and mute included: "@" by name, a dot for @all.
    - All: any unread. Main conversations: a main conversation message or a reply in a followed thread. For you (`Notify::Mentions`): a reply in a followed thread. None: nothing else.
  - Desktop notifications and the Dock number have their own rules (`Store::notify_incoming`, `Store::count_badge`).
- Muted order: last within groups, as the web app lists them.
  - Google Chat section: after pinned and others (`store::section_order`).
  - IRC: at the end of their kind (`store::list_key`).
  - Messages, Rail, Home: by recency.
- The sidebar keeps rows past a section's Show all cut that show as unread or are open (`store::sidebar_rows`).

## Chat search

- Typing in the top bar's field filters conversation names at once and searches messages once it pauses (`Store::queue_search`, `search_logic::searches_itself`). Enter searches them at once.
- Beside a conversation list with a conversation open, typing only filters that list; Enter opens the message results.
- Home lists the first `search_logic::NAME_MATCHES` conversation matches above the message hits, with a row to show the rest, and a line saying messages are being searched or none matched (`search_logic::Rows`).

## Scroll to the asked view

- Each list scrolls to the row of the view asked for, whatever asked, also when it is already on screen. `Store::view_asks` counts every `open`, `go_home`, `open_*`.
  - Sidebar: a conversation, or Home / Mentions / Starred / Calendar / Meet / Mail (`sidebar::view_row`).
  - IRC: a conversation or a view row (`conv_list::open_row`).
  - Messages and Rail: a conversation.

## Older conversations

- `Settings::list_window` holds stale spaces and group chats out of `Store::list` (`store::is_older`): they wait behind Show older, and never while a search query is typed.
- `Store::list` is a `Listing`: rows, indexes, and keyboard stepping go through it.

## Google Chat sections

- Come from `Event::Sections`, held in `Store::sections`; listed in that order (`section_logic::sidebar_order`).
- Shortcuts is always first, Meetings always last; both are the app's own and never move.
- A custom section with no conversation is still listed (its header; unfolded, one muted line).
- A custom `Section` is its id (`PartialEq` / `Hash` ignore the name) because a conversation's `Placement::Custom` can carry an old name. The name shown is `Event::Sections`'.
- Move conversation offers `Store::custom_sections`, from the same list.
- Header menu (`menu::section_items`, three dots or right-click), every header but Shortcuts:
  - Create a space (Spaces only), Create new section.
  - Rename / Delete section (custom only; Delete asks first).
  - The section's two orders (the only place this layout picks them).
  - Move section up / down where `section_logic::moves` allows.
- Create a space, Create new section, Rename section open `section_dialog.rs` (drawn by the window root, info panel field style).
- A space waits in `Store::space` until `Event::ChatStarting` or `OpenChat` closes the dialog, or `ChatFailed` shows why in it. Its people come from New chat (`new_chat::Purpose::Pick`).
- Section writes send their command and close at once; `Event::Sections` redraws the sidebar.
