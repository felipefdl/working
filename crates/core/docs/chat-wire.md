# Chat wire reference

Payloads and server behavior behind the Chat commands. Shapes were captured from the web client unless a line says otherwise. Read-only refusals follow the one rule in `AGENTS.md`.

## Shorthand

- `<triple>`: `["space/<id>", "<id>", 2]` or `["dm/<id>", "<id>", 5]`.
- Positional JSON (`Http::api_json`): index `n` is field `n + 1`; the request header goes at field 100.
- `get_group` answers are the exception: a tag sits at `[0]`, so `[n]` is field `n`.

## Meetings and new chats

- `Command::CreateMeeting` (Meet's "New meeting"): Chat API `create_video_call` without a `group_id`, the same call `StartMeet` makes before it posts.
  - Through `Http::api` as every Chat call (session cookies, XSRF token, public `API_KEY`); none of Calendar's SAPISIDHASH or page key.
  - The server makes the meeting space and answers a video call annotation nothing posts: the meeting is in no conversation and on no calendar.
  - Link: `meeting_space.meeting_url`, `https://meet.google.com/<code>`.
  - Every command gets one `Event::MeetingCreated`; an `Err` is short enough to show, the cause goes to the log.
  - Demo: `demo/mod.rs`. `WORKING_PROBE_MEET_CREATE=1` makes the probe create one empty meeting and print only the link's shape.
- `Command::CreateChat`: one person is `create_dm`; two or more is `create_group` (an unnamed flat space: `has_server_generated_name`, people as `invitee_member_infos`, `should_find_existing_space`), since `create_dm` only makes one-to-one chats.
  - Answers `Event::ChatStarting` before the request, with the chat under `GroupId::starting` (in no list; nothing may be sent for that id), then `GroupUpsert` and `OpenChat`, or `ChatFailed`.
  - An existing chat with those people answers `OpenChat` alone.
  - A new chat starts with `Group::threads` on.

## Sidebar sections and spaces (`engine/sections.rs`)

Shapes come from the web client's code; the `CreateSpace` request was captured from its Create a space dialog with the request blocked.

- `Command::CreateSpace`: `create_group` with a named `SpaceCreationInfo`, `attribute_checker_group_type` `FLAT_ROOM`, the emoji as `avatar_info`, people as `invitee_member_infos`, `should_find_existing_space` false. Answers as `CreateChat`.
- Demo: `demo/sections.rs` answers it and the section commands.

### Reading the roster (`convert::Roster`)

- `paginated_world` in positional JSON with a section request that sets `fetch_roster_sections` (field 13). The first world section response lists all sections at field 9 with sort order (0 at the top).

| Type | Section |
|---|---|
| 1 | direct messages |
| 2 | spaces |
| 3 | custom |
| 4 | apps |
| 5 | pinned conversations |

- `Event::Sections` leaves out pinned and the predefined custom sections (Meetings, `predefined_*`), but move counts positions among all of them.
- Read with the first list of a session (and sent from `world.json` at startup), when a conversation carries an unknown section label (once a session for each), and after the stream's `ROSTER_SECTION_CREATED`, `_DELETED`, or `_UPDATED` (told only when it changed).
- A label whose section the read sidebar does not list puts the conversation back in its kind's section.

### Writing the roster

| RPC | Payload |
|---|---|
| `create_roster_section` | `[[<id>, "<sort order>", "<name>", …, [1]]]`, placeholder key "1" (server makes the key), appended at the end |
| `update_roster_section` | `[<section>, null, [null, [<field>]]]`: rename = field 3; move = field 2 with the listed neighbour's sort order |
| `delete_roster_section` | `[null, <id>]`: id at field 2 (field 1 answers 500) |

- Move: the section goes to the neighbour's place; those between shift toward where it was.
- Update mask: plain field numbers at its field 2. Nested `[[3]]` answers 400.
- Section id: `[type, [4, "<key>"] | null, "<key>"]`; header at field 100.
- Writes run one at a time; each reads the sidebar again and sends exactly one `Event::Sections`, after an `Event::Error` when refused (read-only, empty name, gone section, already first or last) or failed.

## Sending: markup, quote, forward

- `Command::Send` and `Edit` carry composer text with Chat's markers (`*bold*`, `_italic_`, `~strike~`, `` `code` ``, three backticks for a block, `- ` or `* ` for a bullet). `src/markup.rs` answers text without markers, chips moved to match, and format spans.
  - `convert::format_annotations` puts the spans on create and edit requests; `convert::pending_spans` on the message shown at once.
  - The demo and MCP `send_message` use it too.
- Quote and forward: `Command::Send` with `quote: Some(Quoting::Reply(message) | Quoting::Forward(message))`, sent on a new topic (`create_topic`), built by `engine::wire_message_info`.

| `MessageInfo` field | Reply | Forward |
|---|---|---|
| `reply_to` | message id (own conversation and topic), update time (else create time), `type` `REPLY` (1) | same, `type` `FORWARD` (2) |
| `forward` (field 5) | none | fresh 11-char id per forward (`engine::client_id`, URL-safe base64) and the destination conversation |

- Both carry the message itself: the engine uses its held copy when there is one, else the one given. So a message of a window around a search hit, which `Command::Open` drops before the send, still goes out quoted or forwarded.
- A forward may have empty text, may come from the same conversation, and goes out only as a new message (on a thread reply the engine answers `Event::Error`).
- The message shown at once names the source (`Quote::forwarded_from`: held group's name; for a 1:1 DM, the other person's) until the server's answer replaces it.

### `request_header` capabilities

| `ClientFeatureCapabilities` | Value | Without it |
|---|---|---|
| `forward_level` (53) | FULLY_SUPPORTED | server stores a `FORWARD` `reply_to` as a quote in reply (found by sending subsets of the web client's capabilities) |
| `tombstone_level` and `tombstone_in_dms_and_ufrs_level` | both | neither: tombstones left out; `tombstone_level` alone: `list_topics` answers 500 for some spaces |
| `manager_role_level` (56, name is ours) | FULLY_SUPPORTED | `list_members` reports a manager as `ROLE_MEMBER` (3), so a manager write looks like it did nothing |

- A webhook message names itself on `Message.app_profile` (field 16: `displayname`, `avatar_url`); `creator` stays the generic bot. A quote does the same on `QuotedMessageMetadata.app_profile` (field 9).
- A membership system line is built from the `MEMBERSHIP_CHANGED` annotation (`initiator_profile`, `affected_member_profiles`); the server's `text_body` is the generic "Updated room membership."
- A custom emoji is U+FFFD in `text_body` with a `CUSTOM_EMOJI` annotation (range start 0 length 1). The image is `ephemeral_url` when present, else `https://chat.google.com/api/get_custom_emoji_image?custom_emoji_read_token=` plus the token and `&sz=s64`. `update_reaction` and `list_reactors` send the custom emoji's uuid, shortcode, and read token.
  - `Message::text` shows the shortcode in place of the placeholder, and `SpanKind::CustomEmoji::wire` keeps the placeholder and the annotation. An annotation that overlaps one before it, or reaches outside the text, is left out.
  - An edit sends the kept annotation back over the placeholder, with every offset counted on the text sent (`convert::edited_body`). `markup::reparse` finds the emoji by whole shortcode: one that was changed or removed goes out as text, and so does a shortcode typed beside the ones the message had.
  - A quote or forward sends the original's id, not its text, so nothing of its emoji goes out.
- Tombstones: a deleted message comes in `list_topics` as `Message.tombstone_metadata` (field 32; no text, no creator; type 1 for author-deleted), which `convert::message` makes a system line.
- A tombstone's topic has `sort_time` zero, so `convert::topic_time` sorts it by `create_time_usec`.
- `MessageDeletedEvent.tombstone_message` replaces a held message (not seen live).

### Received quotes (`Message` field 37, `QuotedMessageMetadata`)

| Field | Meaning |
|---|---|
| 1, 13 | quoted message id and send time; kept in `Quote::origin` for a reply (app jumps there, `Command::Jump` when not loaded); a forward has none |
| 15 `quote_type` | 1 quote in reply, 2 forward |
| 17 `forwarded_from` | forwards only: 1 source `GroupId`, 5 display name; also seen 2 emoji avatar, 3 avatar token or `""`, 6 = 4 on spaces, 8 `[1]` (none read) |
| 16, 18, 21 | unexplained, not in the `.proto`: 16 always false, 18 is 1 (rarely 0), 21 `{1: 2, 2: 1, 3: 0}` on quotes of app messages |

- `convert::message` sets `Quote::forwarded_from` to field 17's name when field 15 is `FORWARD`, for a forward within one conversation too.
- Demo: seeds one received forward (Riley's DM, from Release train) and answers `Quoting::Forward` with the source's name.

## Read receipts (`Event::ReadReceipts`)

- Sources: `list_topics` with `FetchOptions::ReadReceipts`, and the stream's `READ_RECEIPT_CHANGED`. Both carry a `ReadReceiptSet`: whether receipts are on, and per person the time read up to (everything sent at or before it; usually the exact time of the last message read).
- The event never lists the signed-in user, resolves people like a sender (wire profile, else the users map), puts the earliest reader first, and is empty when receipts are off (many conversations).
- Sent just before the `History` it belongs to, again on `Command::Open` or `Command::Jump` (the app keeps only the open conversation's receipts), and only when it differs from the last one sent.
- A load answer replaces what was sent. A stream event may name only those who just read, so it is merged: a person's time never moves back, a known name stays.
- Nothing cached on disk. The probe prints counts only.
- Demo (`demo/mod.rs`): members read to different recent messages, whoever starts typing has read the newest, an app's conversation has receipts off.

## Reactors (`Command::LoadReactors`)

- `list_reactors` via `Http::api`: `ListReactorsRequest` with the message id and emoji (`engine::wire_message_id`, `wire_emoji`, as `Command::React`), followed while `next_page_token` is non-empty.
- Both commands carry the `Reaction` the asker saw, so neither needs the message in a loaded history. A custom emoji goes as uuid, shortcode, and read token; one without its uuid or token (`Reaction::is_known`) is refused before the request and before the reaction shows, never sent as Unicode.
- A stream event that leaves out a custom emoji's uuid, token, or image keeps the ones held.
- Each reactor is a bare `UserId` resolved from the users map; unknown ids looked up with `fetch_users`; people without a name left out; the signed-in user listed when they reacted.
- One `Event::Reactors` per command, server order, `users: None` on failure (cause to the log). Not on disk.
- Demo: `count` members, demo user first exactly when `Reaction::mine` (`demo::reactor_ids`).

## Threads and mentions

- `Group::threads`: the world item's `inline_threading_enabled` (field 27; `Group` field 44 says the same), or a `threaded_group` (none seen).
  - True on every DM, group chat, app chat, and most spaces; false on some flat spaces, where Chat offers no threads.
  - A thread reply is `create_message` on the topic in every kind and comes back as `is_inline_reply`.
  - `get_group_scoped_capabilities` was not decoded (a guessed request answered 400).
  - Demo: a thread in Riley's DM; answers a DM or group chat reply in its thread.
- `list_topics` with `TOTAL_MESSAGE_COUNTS` returns a starter and a preview of the newest replies (up to 20 read and 1,000 unread). `TopicReadState.total_message_count` includes the starter and tombstones. `unread_message_count` belongs to the thread. Neither `read_message_count` nor `contains_more_unread_replies` tells how many replies are missing.
  - Opening a partial thread (`LoadThread`), or reading it through MCP, requests `list_messages` with the **topic id** and the total as `page_size`. It starts with the starter, oldest first. A sort-time anchor can select a different thread.
  - The app fills the gap up to the first reply already held. A refresh can reuse that prefix if the same reply still joins it to the preview. The topic's sort time remains the history cursor, not the starter's position on screen.
- `Group::mentioned` (unread activity mentions the user, `Message::mentions`) and `Group::unread_kinds` (`direct` by name, `main` not a thread reply, `followed` a reply in a followed thread) say what the unread messages are.
  - The list tells part of it (`convert::group`): its last message, when unread and from someone else, and `followed` from `GroupReadState.unread_subscribed_topic_count`. The engine keeps the rest.
  - Every group change goes through `Engine::update_group`, `upsert_listed`, or `rebuild_groups`, all ending in `engine::settle_mention`:
    - nothing while read;
    - else a loaded held history reaching back past `last_read_time` decides alone (messages from someone else, newer than the cursor), except that it only adds to `followed`;
    - short of one, what the stream, the list, and the search told stays while the read cursor does not move on.
  - A history page that changes them publishes the group (`Event::GroupUpsert`).
  - Followed threads: `list_topics` labels them in `Topic.topic_read_state.topic_label_id` (`THREAD_FOLLOWED`) beside the thread's own `last_read_time`; `History::follows` holds both.
    - A new reply in a thread no page told of loads the conversation's newest page, only when the setting is Main conversations or Mentions and nothing else marks the conversation (`engine::needs_follow`).
    - `TopicViewedEvent`, `TopicLabelEvent`, and `GroupUnreadSubscribedTopicCountUpdatedEvent` update what is held. They come from the schema and were not seen live.
    - The field was present and zero in spaces with no unread followed replies. The meaning of a positive count is inferred from the field name.
  - `Engine::seed_mentions` runs once the list is in at startup, after `Command::Connect`, and after the stream returns from offline (`sync_world_and_mentions`). It reads the newest page of the Mentions search once (no paging; leaves the shortcut's hits, cursor, and `mentions.json` alone) and marks through `update_group` each listed unread conversation with a hit from someone else newer than its `last_read_time` (`engine::seeds_mention`).
  - The Mentions search answers direct @mentions only, never @all. An @all that arrived while the app was closed shows only as the list's last message or through the conversation's history.
- History prefetch (`Engine::prefetch_histories`; order in `engine::prefetch_order`): at startup from the cached list, once the list is in, and after `Command::Connect`; three `list_topics` at a time.
  - Cap `PREFETCH_MAX` = `HELD_HISTORIES`, since each one past what memory holds pushes an earlier prefetched history out.
  - Each page settles the marks through `refresh_history`'s `settle_held_mention`. An unread conversation past the cap shows an @all that is not its last message only once its history loads.
  - The probe prints counts of listed, unread, muted, mentioned conversations and arrived histories. The demo derives the marks from its messages; its user follows the threads they wrote in.

## Conversation actions

`SetPinned`, `SetMuted`, `SetNotify`, `MarkUnread`, `SetHidden`, `SetBlocked`, `MoveToSection`, `Leave`, `DeleteConversation`.

| Action | Wire |
|---|---|
| Pin | page RPC `XZhsdc` `[<triple>, 1\|0]` |
| Hide | page RPC `n7ICcf` `[<triple>, 1\|0]` |
| Delete a space | page RPC `U3Vwwb` `[<triple>]` (`engine::delete_arguments`) |
| Block a space | page RPC `BFhA9d` `[null, <triple>, 1, 0]` |
| Block a DM's person | `BFhA9d` `[["<user>", "human/<user>", 0], null, 1, 0, null, <triple>]` |
| Unblock a DM's person | `BFhA9d` `[[...], null, 0, null, null, <triple>]` |
| Leave | `remove_memberships`, the user's own id as the one `member_ids` entry |
| Mute, notify level | `update_group_notification_settings` `{1: GroupId, 2: {2: room_state, 3: {1: 2 mute \| 1 unmute}}}` |
| Move to section | `remove_group_label` (current user section), then `apply_group_label` `{1: {1: CUSTOM_SECTION, 2: "<section id>"}, 2: GroupId}`; back to kind's section is the removal alone |
| Mark unread | `set_mark_as_unread_timestamp` `{1: GroupId, 2: usec}` |

- Not captured, refused: unblocking a space, blocking a group DM or an app, deleting a 1:1 DM.
- Muting echoes, unchanged, the raw `room_state` of the held `paginated_world` item (left out only when it has none).
- Notify level sends raw `room_state` with the current mute state: 4 all, 5 main conversations, 2 mentions, 3 none. The proto enum names only 0 to 3; the server reports 4 and 5 too. `convert::notify` reads the raw value.
- The web client was never seen removing the Meetings label (`predefined_meeting_chat`), so a meeting chat only gains the new label and is never moved back.
- Mark unread: `Command::MarkUnread { from }` sends the newest message's time (sidebar menu), or with `from` that message's time (message menu).
  - The held read cursor moves to just before that time; `convert::group` does the same with a listed mark (`convert::marked_cursor`), so that message and later count as new. Stream read-state and mark events keep it there.
  - Only the conversation-level request was captured; sending one message's time is an inference that the server takes any time.
  - `MarkRead` first sends it with 0 when the held item carries a mark.
- Hidden and blocked come from `hide_timestamp` and `blocked`. A new message in a hidden group asks for the list again, so the server decides whether it comes back. A group the user left or deleted leaves the world (`convert::is_member`).
- `Group::can_delete`: a space whose `membership_role` is `ROLE_OWNER`.
- Demo: hidden and blocked stay flagged (a new message brings a hidden one back); `Leave`, `DeleteConversation`, and blocking a space remove the group; `MoveToSection` names the section as the demo's sidebar names it then (seeded from `SECTIONS` in `demo/data.rs`; a gone section answers `Event::Error`). "Coffee chat" is the deletable space.

## Conversation details (`Command::LoadInfo`, `engine/info.rs`)

- Answers `Event::Info`:
  - members of `list_members` with `membership_role` (signed-in user included; owners, managers, members, each A to Z, `model::sort_members`);
  - from `get_group`: `space_details`, history from `retention_settings` (`PERMANENT` on, `EPHEMERAL_ONE_DAY` off; none for app chats), and the rights.
- `can_manage`: `GroupScopedCapabilityList` field 2 (`GetGroupResponse` field 12, the web client's `canUpdateRoomMembershipRoles`), else owner or manager.
- `can_add`, `can_edit`, `can_set_history` follow `Group::space_permissions` (`MANAGE_MEMBERS`, `EDIT_SPACE_PROFILE`, `TOGGLE_HISTORY`; owners and managers by `owners_allowed`, members by `members_allowed`).
- A space that sends no such setting lets every member do them: inferred, not checked against Google (a plain member's rights on a default space were never seen).
- A group chat with a space id can be named and added to; a DM can only toggle history.

### Writes

| Command | Wire |
|---|---|
| `AddMembers` | `create_membership` (proto, user id as `member_ids`) |
| `RemoveMember` | `remove_memberships` |
| `Rename`, `SetDetails` | `update_group` with `NAME` or `SPACE_DETAILS` mask (empty strings clear details) |
| `SetHistory` | `update_group_retention_settings` JSON (`info::history_request`): `[<group id>, [1 on \| 2 off], <client id>]`, header at 100 |
| `SetRole` | `update_membership_role` via `Http::api_json` (`info::role_request`): field 1 a list of `[null, <role>, ["<user id>"], [["<space id>"]]]`, header at 100 |

- `MembershipRole`: 3 member, 4 owner, 6 manager.
- Each write reads the conversation again and sends exactly one `Event::Info`. A refusal (read-only, wrong kind, removing yourself) or failure sends a short `Event::Error` first. A successful `Rename` also sends `GroupUpsert`.
- Stream events that change membership, the group, or retention reload the list.
- In the web client's role capture, right after the owner call came one more making the earlier owner a member; whether the web client sent that by itself is unknown.
- Page RPC `itoCId` (from the web client's code) is not the role write: every shape tried was refused with `InvalidArgumentDataError`.
- `Http::page_rpc` refusal: HTTP 200, no payload, error at `[0][5]` (`[16, null, [[<error type>, …]]]`); it turns that into an error.
- Demo (`demo/info.rs`): the demo user owns "Coffee chat", manages "Release train", is a plain member of "Product launch".

### `get_group` positional answer

- Field 12: `[[numbers], bool, bool, …]` (a list, then about 80 bools), returned for fetch options `[0, 1, 4, 5, 6]`; for a space's owner, field 2 is true.
- `list_members` reports `membership_role` 4 for an owner and 3 for a person just added.
- A default-settings space sends no `space_permissions` (48) and no `space_details` (37); `retention_settings` (16) is `[1]` with history on.

## Search and links

- `Command::Search { group: Some(..) }`: the web client's conversation filter in `SBNmJb` (field 7 → 1 → 2, a `<triple>`) is ignored by the server (every variant answered the same global hits or nothing). `Engine::search_hits` reads the global best matches page by page (up to 10 pages) and keeps the conversation's, up to 20. MCP `search_messages`' `conversation` goes through it.
- `model::conversation_link`: `https://chat.google.com/room/<id>` for a space, `https://chat.google.com/dm/<id>` for a DM or group chat (the web client's message-link prefixes), `None` for `GroupId::starting`. What the web client's "Copy link to this conversation" copies, and whether it offers it on DMs, is unconfirmed.
