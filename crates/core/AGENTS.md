# crates/core

`gchat-core`: session, protobuf API, WebChannel stream, disk cache, and the MCP server (loopback by default). No GPUI types.

## Conventions

- `src/model.rs` is the public resolved shape (names, byte ranges, absolute URLs). `src/convert.rs` maps wire protobuf onto it. `src/proto.rs` is generated from `proto/googlechat.proto`; edit the `.proto`, never the generated file.
- `proto/googlechat.proto` is the hand-maintained reverse-engineered schema (from purple-googlechat). Add fields when the wire needs them; do not invent names or numbers.
- A request the `.proto` cannot express (such as the starred-message world section) goes through `Http::api_json` in the web app's positional JSON (index `n` is field `n + 1`), copied from a captured web request. Batchexecute RPCs go through `Http::page_rpc`.
- Uncaptured actions (unblock a space, block a group DM or an app, delete a 1:1 DM) are refused. Never guess a payload; capture it from the web client first.
- Timestamps are `Micros` (microseconds since Unix epoch), as Chat reports them.
- Cache writes go through the atomic temp-file rename in `cache.rs`.
- Short-lived files with account content (an attachment in the viewer, a pasted picture) go to `paths::scratch_dir()` through `write_private` (folder 0700, file 0600), never the system temp dir, which other Linux users share. Cookies and the MCP token use `paths::create_private`.
- Demo photos: the rules are in `src/demo/photos/README.md`.

## Read-only mode

- `WORKING_READONLY=1` refuses every write `Command` (chat, sections, conversation actions, details, mail, calendar, `CreateMeeting`) and every MCP write tool, each with its command's normal failure answer. Reads pass: `LoadInfo`, `LoadReactors`, `Search`, `seed_mentions`. Probe write steps need it unset.

## Browser, session, and secrets

- `src/browser.rs` alone owns the browser the engine presents. Never a literal user agent, `wreq` profile, or browser header outside it. Every client comes from `browser::client` or `pinging_client`, every request from `browser::request`, `get`, `post`, or `redirected` with a `browser::Kind`.
- To change one of a kind's headers, pass it in a map to `RequestBuilder::headers` (replaces). Never `RequestBuilder::header`: it adds a second value.
- The macOS identity is Safari 26.0 on purpose: its JA4 and HTTP/2 settings match `WKWebView` byte for byte; newer Safari 26.x profiles do not. Don't upgrade it.
- The engine verifies certificates against the OS trust store (`browser.rs` `ROOTS`, via `rustls-native-certs`). `wreq`'s `webpki-roots` feature stays off: a bundled root list would refuse a company root the system trusts.
- The `API_KEY` in `http.rs` is the public Chat web app key. Keep it. Attachment downloads omit `Origin` and `Referer` (`Kind::Image`, `Kind::Download`): with them, Google answers 204.
- Never log SetOSID form values, the Meet meeting token, a Meet refusal body, cookies, tokens, or mail text. `Landing::NotOpened` (a hand-back `hand_back` cannot take) is never `SignedOut`.
- Drive downloads never touch the disk cache. Don't use `drive.google.com/uc?export=download`: it adds `authuser=0` and lands on sign-in. An HTML answer is an error.
- Meet (`src/meet/`) has no `.proto`: `meet::wire` works by field number. WebRTC and codecs are `crates/meet`, so `Room` takes an `Offer` and gives a `MediaSession`.
- Calendar: a 401 opens the session again once. `cargo run -p gchat-core --example probe` reads it; `WORKING_PROBE_CALENDAR_WRITE=1` also creates, renames, and deletes one private test event. Reminders fire once per event id and start.
- Never load `cookies.json` into another browser to capture requests: Google then refuses the session for every client, and the user has to sign in again.
- `cookies.json` has two writers, both through the merge in `lib.rs`: the sign-in and the chat side. `Engine::session_loop` flushes the jar every two minutes. A copy on another machine is not kept in step.
- One sign-in serves Chat, Gmail, and Calendar: a sign-in page answered to any of them signs the whole app out (`http::asks_sign_in` → `SignedOut`). Other failures stay `MailFailed` or `CalendarFailed`.

## Chat wire gotchas

- `request_header` must keep `forward_level` (53), both tombstone levels, and `manager_role_level` (56). Dropping one breaks silently: forwards stored as quotes, tombstones lost or 500s, managers read as members.
- `Http::page_rpc`: a refusal comes as HTTP 200, no payload, the error at `[0][5]`. Treat that as failure, never success.
- Roster writes: the update mask is plain field numbers (nested `[[3]]` answers 400); the delete id goes at field 2 (field 1 answers 500).
- In positional JSON, `get_group`'s answer has a tag at `[0]`, so `[n]` is field `n` there.
- Notification levels send raw `room_state` (4 all, 5 main, 2 mentions, 3 none); the proto enum names only 0 to 3. Muting echoes the held raw `room_state` unchanged.
- Scoped search: the server ignores the conversation filter, so `Engine::search_hits` filters the global hits (up to 10 pages, keeps 20).

## Chat behavior contracts

- Only `src/markup.rs` reads composer markers; the app never does.
- Conversation actions change the held group and publish it before the request, then put the old value back with a short `Event::Error` on failure. `Leave`, `DeleteConversation`, and blocking a space drop the group only once the server agrees.
- Hidden and blocked groups stay in `Event::World` with their flag. They never count as unread, never notify, and are left out of MCP and history prefetch.
- `Event::ReadReceipts` is sent again on every `Open` or `Jump` (the app keeps only the open conversation's). Stream events merge; a person's time never moves back.
- `Group::threads` is `inline_threading_enabled`; it is false on some flat spaces, where Chat offers no threads.
- `Group::mentioned` comes from messages and the Mentions search. The search never returns @all, so check the list's last message and the held history for broadcasts.
- A space with no `space_permissions` lets every member add, edit, and toggle history. That is inferred, not checked against Google.
- A quote or forward carries its message on `Quoting`, so it survives the history dropping that message. A forward goes out only as a new message, never a thread reply.

## Gmail

- Not the official Gmail API (it refuses cookie auth): the web page's sync JSON (`bv`, `fd`, `s`) and `/_/upload`. Field map in `docs/gmail-protocol.md`.
- Send only: `GET mail.google.com/mail/u/0/`, `POST /sync/u/0/i/bv`, `/i/fd`, `/i/s` for the documented changes, `/_/upload` and its answered URL, and GETs of attachment and image URLs from an answer.
- Built-in folders and categories are Gmail searches. Keep their unread counts (`MailFolderUnread`) separate from the user’s own `MailLabels`. Only the inbox starts the watch and feeds new mail notifications.
- Label changes only: read, unread, archive, inbox, Trash, Move to inbox from Trash, Not spam, star, and the user's own `^x_…` labels. Never report spam, permanently delete, make or delete labels, or send the web client's bulk `^us` removal.
- Drafts only: a new thread's, a reply's (saved right before send), and an agent's that Working holds. Never change or discard a draft Working does not hold.
- A forward is a new email on a new thread, never the web client's in-thread forward.
- Never open Gmail in a browser: the web client clears unseen marks.
- Live write checks run only on the thread `Working write capture` or on mail to the signed-in address (subjects in `docs/gmail-protocol.md`).
- A label change needs the message ids (`fd` first): without them Gmail answers 0 and nothing changes.
- Never `OP_CREATE` or `OP_SAVE_DRAFT` the same id again to edit a draft: Gmail accepts it and keeps the first wording. Use `OP_EDIT_DRAFT`.
- Mail the user is a recipient of carries `^i` (never `^u`): Gmail keeps only the sent copy of mail to oneself.
- A reply is saved as a draft before it is sent; sent without it, Gmail cuts the signature into a kind-3 part.
- Body HTML: everything inside `<div dir="ltr">`, never `<p>` (other clients draw its margins).
- Every mail failure is `MailFailed`, never `SignedOut` (Chat may still work), except a sign-in page.
- Writes are optimistic: shown at once, rolled back on failure. Agent-only writes (star, label, drafts, forward, `agent_*`) have no `Command`.
- Each sync call has its own deadline (`READ_TIMEOUT` 20 s, `WRITE_TIMEOUT` 30 s) and answers "Gmail did not answer in N s", never an endless Loading. Reads never wait behind writes.
- Every mail command gets exactly one answer the view waits for (`MailThreads`/`MailMessages`/`MailFailed`, or `MailWritten`); only `StopMail` drops answers on their way.
- Writes run one at a time through `Engine::mail_writer` in command order; refused ones queue too. So the app matches each `MailWritten` to its commands in order.
- A change of Gmail's shapes is fixed in the named paths at the top of `mail.rs` and in `docs/gmail-protocol.md`; tests are hand-written fixtures in those shapes.

## MCP

- `mod.rs::admit` checks in order: origin (403 for a web page), path (404, before the secret is read), then the secret (401). Origin and secret apply on every address.
- Tools call `pub(crate)` engine accessors, never `Command`s, so they work without the app having opened that product.
- `send_message` goes only to a conversation read with `read_conversation` since the last send (`chat::Reads`). A write needs an id or full name.
- Mail tools answer only while `Engine::mail_on` ("Mail is turned off in Working." otherwise, without contacting Gmail), and stay listed either way.
- Mail writes refuse in this order: `mail_write` off, then read-only, then Mail off.
- Agent mail writes answer on their own channel (`MailJob::Write::answer`), never `Event::MailWritten`, which the app matches to its own commands.
- Batch mail tools (archive, mark, star, trash, restore, not spam, label) write each thread in turn and are an error only when none succeeded.
- Agent calendar writes send no `CalendarWritten`; the reminder watch and the shown range read events again.
- Meet call tools go through `meet::live`, since the call runs in the app's window.

### Not tools, and why

- Joining a call and sharing the screen in one: a call needs its window, which owns the microphone and the speaker, and a share needs the system's picker, which only a person answers. `start_meet` answers the link and sends no `MeetStarted`.
- A presence that sticks: the app sets presence again from its own activity settings.
- Unblocking a space, blocking a group chat or an app, and deleting a one-to-one DM: not captured from the web client, refused by the engine.
- Hiding calendars in the view is a display setting of the app, not a calendar write.

## Deeper references

- Touching `mail.rs`, Gmail's shapes, uploads, drafts, signatures, or engine mail state? Read `docs/gmail-protocol.md`.
- Touching Chat RPC payloads (sections, quote/forward, receipts, mentions, conversation actions, roles, details)? Read `docs/chat-wire.md`.
- Touching `browser.rs`, session opening, SetOSID, cookies, Drive downloads, or Calendar auth and reminders? Read `docs/session.md`.
- Touching `src/meet/` RPCs or media-session captures? Read `docs/meet-protocol.md`.
- Touching `src/mcp/` beyond tool schemas? Read `docs/mcp.md`.
