# MCP server (`src/mcp/`)

Tool names, arguments, defaults, and refusal texts live in each tool's schema and code (`tools/list`); this file keeps what the schemas do not say.

## Layout

- One server, `working`, at `/mcp`, in both protocol revisions. `McpStatus::Running` carries the address actually bound.
- Groups, each switched on by itself in `McpConfig`: chat (`chat.rs`, `chat_messages.rs`, `chat_manage.rs`), mail (`mail.rs`), calendar (`calendar.rs`), Meet (`meet.rs`). `shared.rs` holds the loose argument parsing, the tool result, and the time and text words every group uses.
- `tools/list`: tools of the groups that are on, in that order. `tools/call` runs a tool only in the on group that owns it (`Group::owner`, through each group's `owns`), else `Unknown tool`.
- Instructions: one opening sentence plus each on group's part, built once when the server starts. The mail part says once what every mail tool shares (answers only while Mail is on, reading leaves threads unread, Markdown or HTML bodies, files and pictures by absolute path, writes are real and immediate).
- A settings change (such as `allow_send` or `mail_write`) restarts the server.
- Tools stay few, named for what a person asks.
- Mail write tools are listed only with `McpConfig::mail_write`; calendar writes with `calendar_write`.
- The demo serves no MCP ("Agents are off in demo mode").

## Chat tools

- A tool for every action the app offers, each calling the engine method its `Command` arm calls (`engine/messages.rs`, `engine/info.rs`, `engine/sections.rs`), so the app shows an agent's change as its own.
- Read tools are always listed. Write tools are listed and run only with `allow_send`.
- `conversation` accepts a name or an id; a write needs the id or full name; a person a destructive tool names needs the exact email or full name.
- `read_conversation` labels thread previews that omit replies. Pass the indicated `thread` to read the starter and all replies, oldest first. If Google Chat cannot return the whole thread, the tool reports an error instead of presenting a preview as complete.
- `chat::Reads` (kept by the server, shared by every client, since the server keeps no sessions):
  - `send_message` goes only to a conversation read with `read_conversation` since the last send.
  - It remembers the messages `read_conversation` showed (16 conversations, 2000 messages each), since reading does not load a history into the engine.
  - A message tool takes the engine's copy, else the remembered one, else refuses and asks for a read. A change to a message forgets its remembered copy.
  - A custom emoji is named by its shortcode and sent with the uuid and read token of the reaction on the message: the engine's copy, else the remembered one when the engine's came without them. With neither, as for the first reaction with it, the tool refuses.

## Meet call tools

- `meet_call` reads the call the user is in; `meet_call_mute`, `meet_call_camera`, `meet_call_hand`, `meet_call_say`, `meet_call_admit`, `meet_call_deny`, `meet_call_notes`, `meet_call_leave` act in it.
- The call runs beside its window, outside this crate, so they go through `meet::live`: the window registers its call, keeps a `Status` current, and takes each `Ask` as a press of its own control.
- Acting tools: listed and run only with `McpConfig::meet_write`; refused while the call is still joining (leave aside); answer that there is no call when none is registered.
- Someone at the door is answered by their device, and only when exactly one person waiting has the name asked for.
- `meet_create_meeting` (`Engine::create_meeting_link`, what `Command::CreateMeeting` makes) is a write behind `meet_write`. `meet_upcoming` lists the next 7 days' events with a Meet link.

## Mail tools

- Reads call `Engine::mail_threads`, `mail_messages`, `mail_labels` (labels as last told, else read from the inbox), and `mail_file` (`mail::Client::fetch`), leaving the lists the app holds alone.
- Paging: page n reads `Engine::mail_threads(mailbox, n - 1)`, 50 threads a page; the answer ends with the next page's call; Gmail's later pages can repeat a few threads.
- `mail_read_thread`: each email's id; quoted earlier emails left out (`mail::html_to_text_unquoted`) unless asked; a `Bcc:` line where Gmail has one (`MailMessage::bcc`); a draft marked not sent (`MailMessage::draft`); files numbered. Gmail follow-up nudges are left out, as in the app.

- `mail_attachment`: over 25 MB refused; saved with `paths::write_private` under `paths::scratch_dir()`; answers name, type, size, path on its own line, and for a text type (`text/*`, JSON, XML, CSV) its text (HTML through `html_to_text`).
- `mail_html`: each email as its own page under `scratch_dir()`; answers paths and sizes, never the HTML.
  - Page: `MailMessage::html` (plain text when none) under a from/to/when table, with a CSP that lets only images and styles load (`SAVED_CSP`).
  - Images only Gmail's cookies open (`mail::is_mail_url`, found with `mail::image_addresses`, which the app's `mail_page::route_images` reads too) are downloaded through `Engine::mail_file` and embedded as `data:`, up to 25 MB an email; one that fails stays as its address and the answer counts it. Web images stay as addresses.
- `mail_eml`: each email as sent, RFC 5322, `<id>.eml` under `scratch_dir()`.
  - `Engine::mail_original` (`mail::Client::original`) downloads from Gmail's "Download message" address (`mail::original_url`: `view=att`, `permmsgid` the message id, `disp=comp`, `ik` the page's id key from `Session::id_key`).
  - An answer that starts as a page is no message and fails. Drafts and emails over 25 MB are skipped with a per-email note; an error only when none was saved.
- `mail_reply` and reply drafts: recipients only from `mail::reply_recipients` of the answered email, never from the call (`to` refused); the default answered email is the newest sent one not from the user, never a draft.
- `mail_forward`: `Engine::agent_forward` carries the forwarded email's files and pictures; added `attachments` come after them.
- `mail_draft` with `draft`: `Engine::agent_update_draft` replaces the held draft with the call's whole email, same id; another kind or an id not held is refused.
- `mail_send_draft`: a draft not held (sent, or saved before Working restarted) is refused and stays in Gmail's Drafts for the user.
- `mail_discard_draft` and `mail_trash` (exact thread ids only) are annotated destructive; only the user takes a thread back out of Trash.
- `mail_label`: names of existing user labels, resolved with `find_label` against `mail_labels`.
- Not offered: spam, making or deleting a label.
- Write path: `Engine::agent_compose`, `agent_reply`, `agent_forward`, `agent_draft`, `agent_update_draft`, `agent_send_draft`, `agent_discard_draft`, `agent_archive`, `agent_mark`, `agent_star`, `agent_label`, `agent_trash`: the ordered write queue, the change shown at once, the follow-up reads, so the app's lists follow an agent's write.
- Bodies (`body_of`) and files (`files_of`): see their code. A picture inside the email is not an argument: an `<img>` with an absolute path or `file://` src goes inline (`gmail-protocol.md`).
- The app's own composer sends `MailBody::Text`, which no tool offers.

## Calendar tools

- Reads: `Engine::calendar_list`, `calendar_events`, `calendar_event`.
- Writes (with `calendar_write`): through `EventDraft`, `EditScope`, `Rsvp` (`Engine::calendar_save`, `calendar_delete`, `calendar_respond`), taking every setting and refusal of the app's event editor.
- After an agent's change, the reminder watch and the range the app shows read events again (no `CalendarWritten`).
