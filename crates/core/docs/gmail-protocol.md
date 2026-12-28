# Gmail protocol

Gmail (`src/mail.rs`) is neither the Chat API nor the official Gmail API (that one refuses cookie auth). It calls the sync JSON the Gmail page itself uses. Every answer index is a named path at the top of `mail.rs`; this file is the field map those paths come from. A change of Gmail's shapes is fixed in both; tests are hand-written fixtures in these shapes, with made-up people only.

## Endpoints

| Call | Use |
|---|---|
| `GET mail.google.com/mail/u/0/` | opens the session (once) |
| `POST mail.google.com/sync/u/0/i/bv` | a mailbox's threads |
| `POST .../i/fd` | a thread's emails |
| `POST .../i/s` | a change (the ops below) |
| `POST mail.google.com/_/upload` | files and inline images, before the draft is saved |

## Session

- Opening loads `mail.google.com/mail/u/0/` once with a jar of the `.google.com` and `accounts.google.com` cookies. The redirects through accounts.google.com and `SetOSID` set Gmail's own cookies (see `session.md`).
- Landing anywhere but mail.google.com means signed out.
- `_GM_setData` keys on the page:

| Key / path | Holds |
|---|---|
| `w43KIf` `[1]` | the `x-framework-xsrf-token` value, whole |
| `w43KIf` `[2]` | the id key (`Session::id_key`, used as `ik`) |
| `GLOBALS[2]`, `GLOBALS[3]` (build label) | fill the captured `x-gmail-btai` template with user agent, offset, time zone |
| `sBEv4c` `[6][1][0]` | send-as identity `[email, …, name at 4]`; else `GLOBALS[10]` (email alone) |
| `w4hJLd` | rich settings, signatures (below) |
| `sBEv4c` entry tagged `"p"` | plain settings as `[name, value]` pairs (below) |

- A 400 or 401 (or an `["er",…,400|401,…]` answer) opens the session again once, which fetches a new token.

## `bv` (thread list)

- Request: the captured template with:
  - `[0][3]` query: `in:inbox`, `is:starred`, `in:sent`, `in:all`, `in:<label id>`, a built-in folder query below, or the search text.
  - Snoozed, Important, Scheduled, Drafts, Spam and Trash use `in:snoozed`, `is:important`, `in:scheduled`, `in:drafts`, `in:spam` and `in:trash`.
  - Categories use `category:purchases`, `category:social`, `category:updates`, `category:forums` and `category:promotions`.
  - `[0][1]` page size (50, as the web client asks).
  - `[0][9]` page index; page `n` starts at thread `n × size`.
- Later pages can answer a few more threads and overlap, so appending dedupes by id.
- Answer:

| Path | Meaning |
|---|---|
| `[2]` | threads newest first (null when none) |
| `[11][0]` | 1 when older threads exist |
| `[6][0]` | rows `[label, unread, total]`; the `^i` row's unread is the inbox badge (same as the Atom feed's `fullcount`) |
| `[1]` | label rows (every list answer) |

## Labels

- Rows in `[1]`: `[[id, name, …], n]`.
- User's own labels: `[0][17] == 2` (Gmail's are 5, categories 1, others more), ids `^x_…`.
- `[0][1]` is the full name with `/` between parent and child.
- `[0][14]` is `[text, background]` as `0xRRGGBB` numbers, absent without a color; the label's color is the background.
- A label's unread count is its `[6][0]` row.
- `in:^x_…` lists a label's threads by id, so names with spaces, slashes, or accents need no escaping.
- `MailLabels` is sorted by name, case-insensitively.
- Built-in folders use the unread column of `[6][0]`, not the total or the inbox-only `^sq_ig_i_…` rows. Missing rows carry no count. Snoozed has no confirmed count row.

| Folder | Count row id |
|---|---|
| Important | `^io_im` |
| Scheduled | `^scheduled` |
| Drafts | `^r` |
| Spam | `^s` |
| Trash | `^k` |
| Purchases | `^assistive_purchase` |
| Social | `^smartlabel_social` |
| Updates | `^smartlabel_notification` |
| Forums | `^smartlabel_group` |
| Promotions | `^smartlabel_promo` |

## Threads and messages in `bv`

- Thread: `[[subject, snippet, ms, id, [messages oldest first], …], n]`.
- Message: `[id, [1, email, name?], …, ms at 6, …, labels at 10, attachments at 11]`.
- Follow-up nudge: Gmail may append a placeholder `msg-a:bump-…` whose From is `(unknown sender)` (or missing). It is not an email: lists leave it out of senders and the message count, and a thread read leaves it out of the emails shown. Its labels still count for unread and starred. A label change still names every id `fd` answered, the placeholder included.
- Unread: a message labelled `^u`. Starred: `^t`.
- Has files: an attachment with `[0][0] == 1` (`0` is an image inside the HTML). `^fhas` does not mean attachments.
- Names go through `mail::clean_name` (trimmed, one pair of wrapping quotes removed). Gmail leaves some as `"Jordan Park"`, `'Jordan Park at jpark@example.com' via Team`, or with a lone leading apostrophe.

## `fd` (thread read)

- Request `[[[id, 1]], 2]`; it leaves the thread unread.
- Answer `[1]` entries: `[id, [summary, [message summaries]], [[message id, detail]], …]`.
  - `[1][0][1]` of the entry: the thread's subject.
  - Summary: `[id, from, ms, labels, …]`. A draft Gmail holds (not sent) carries `^r` (`MailMessage::draft`). A follow-up nudge (`msg-a:bump-…`, From `(unknown sender)`) is left out of the emails `mail::Client::messages` answers; `thread_detail` still holds it so a label change can name its id.
  - Detail: `[to, cc, bcc, reply-to, subject, [null, [parts]], snippet, Message-ID, [References], In-Reply-To, …, attachments at 13, …]`.
  - HTML: every part's `[2][1]`, in order.
  - Bcc (`DETAIL_BCC`, `MailMessage::bcc`) is carried only on the user's own sent emails.
- Attachment entry: `[[regular, part id, 1, [image, url, name, mime, size, [token, hash, null, sha]]], null, cid, null, [blob path, size, crc, n, null, magic], null, cid]`.
  - `mail::thread_detail` keeps each email's entries as answered (`ThreadDetail::files`) for a forward.
  - The absolute `mail.google.com` URL (and an inline image's `view=fimg` URL in the HTML) needs Gmail's cookies: fetch it through `mail::Client::fetch`.

## `s` (a change)

- Request: `[null, [[[op index, [thread id, payload]], …]], [1, sync version, null, null, [null, 0], null, 1], [earlier ms, op count, now ms, 1 when it sends, 90], 2]`.
- Answer: `[[[[op index, code, null, new sync version], …]], …]`; code 0 is accepted.
- Gmail takes any op index (1 in a fresh session) and any sync version (0 or stale), so the session counts its own.

### Payload slots

| Payload slot | Const | Use |
|---|---|---|
| `[1]` | `OP_SAVE_DRAFT` | `[message as a draft]`: save a reply's draft in its thread |
| `[2]` | `OP_CREATE` | `[[subject, null, now ms, thread id, [message as a draft]]]`: make a new thread with its draft |
| `[6]` | `OP_LABELS` | `[[added], [removed] \| null, [message ids]]` |
| `[9]` | `OP_DISCARD` | `[message id]`: discard a draft |
| `[13]` | `OP_SEND` | reply: `[message, answered message id, 1, null, [now ms]]`; new: `[message, null, 1]` |
| `[13]` | `OP_EDIT_DRAFT` | same slot as send, message as a draft (below) |

### Label changes (`OP_LABELS`)

- The message ids are required: without them the answer is still 0 and nothing changes. So a change reads the thread with `fd` first.
- A thread whose read finds no emails (one Gmail does not have) is refused before anything goes.

| Change | Added | Removed | On |
|---|---|---|---|
| Mark read | `^o` | `^u` `^us` | every email |
| Mark unread | `^u` | | newest email |
| Archive | `^a` | `^i` | every email |
| Move archived mail to inbox | `^i` | `^a` | every email |
| Trash (`Client::trash`) | `^k` | `^i` | every email |
| Move from Trash to inbox (`Client::restore`, `RestoreFrom::Trash`) | `^i` | `^k` | every email |
| Not spam (`Client::restore`, `RestoreFrom::Spam`) | `^i` | `^s` | every email |
| Star (`Client::star`) | `^t` | | newest only, as Gmail's star: `[["^t"], null, [newest id]]` |
| Unstar | | `^t` | every email: `[[], ["^t"], [all ids]]` |
| User label (`Client::label`) | `^x_…` | `^x_…` | every email: `[[added], [removed] \| null, [all ids]]` |

- Trash's labels come from a [captured thread Delete](https://github.com/KartikTalwar/gmail.js/blob/548667244dc12b7417ba83fddff8c350bbb7881e/test/testdata-parser.js).
- Moving from Trash to the inbox uses `[ ["^i"], ["^k"], [all ids] ]` in slot 6. A live round trip confirms that the thread leaves Trash, appears in the inbox and can return to Trash.
- Not spam uses the same label change with `^s` in place of `^k`. The web client's exact Not spam operation is unconfirmed. This changes folder labels only and makes no claim about spam filter training.
- `mail::check_user_labels` refuses any id other than `^x_…`, or nothing to change, before anything goes.

### The sent message

Slots are `SENT_*` in `mail.rs`.

| Field | Reply | New email (and forward) |
|---|---|---|
| id | client-minted `msg-a:r<random i64>` | same |
| from, to, cc, subject | yes | yes |
| bcc (`SENT_BCC`, slot `[4]`) | never | same address shape as to/cc, left out when empty |
| body parts | `[[0, written html], [2, Gmail's quote]]` | only the written part |
| labels | `^pfg` (pending; Gmail makes it `^f`) | draft: `^all ^r ^r_bt ^io_im ^io_imc3`, no kind |
| In-Reply-To | answered detail's Message-ID | none |
| kind `[74]` | 2 | 1 |
| flags `[42]` | `[0, 0, 0, null, 0]` | `[0, 0, 1, null, 0]`; `[0, 0, 0, null, 0]` when signed |
| session id | `s:<16 hex>\|#<id>\|0` | same |

- Bcc was found by sending, not from a web capture: the hidden recipient gets the email, its copy shows only `To`, no Bcc header, and `fd` records it as bcc.

## Reply, new email, forward

- Reply: saved as a draft in its thread first (`OP_SAVE_DRAFT`), then sent (`OP_SEND`). Sent without the draft, Gmail cuts the signature into a kind-3 part (see signatures).
- New email (`Client::compose`): two changes on a client-minted thread id (`thread-a:r<random i64>`, `mail::new_thread_id`):
  1. `OP_CREATE` makes the thread with the draft.
  2. `OP_SEND` sends that same message (same id), which turns the draft into the sent email.
- Forward (`MailForward`, `Client::forward`): not the web client's forward (which forwards inside the source thread). A new email on a new thread, sent as a compose (`Session::send_new`).
  - Subject: `Fwd: ` plus the thread's, not doubled (`mail::forward_subject`).
  - Body: what the user wrote, then `mail::forwarded_html`: `<div class="gmail_quote gmail_quote_container">` with the `gmail_attr` lines `---------- Forwarded message ---------`, From, Date, Subject, To, Cc (when there are copies), then the email's HTML.
  - Reads the thread with `fd` first; refuses a message id not in the thread, or a draft.
  - Carries the forwarded email's files and inline images as Gmail holds them, then its own files.
- Agent draft: the first step alone (`Client::save_draft`: `OP_CREATE` for a new email, `OP_SAVE_DRAFT` for a reply, checked as a send is). Answers `mail::Draft` (built message, thread, answered id, to, cc, bcc).
- `Client::send_draft`, any time later, is the second step (`OP_SEND`) with that message exactly as last saved.
- A second `OP_CREATE` or `OP_SAVE_DRAFT` under the same id is accepted, but Gmail keeps showing the first wording. Change a draft with a draft edit, never another save.
- A send into a thread Gmail does not have yet is refused (code not 0).
- Mail to oneself: Gmail keeps only the sent copy, so a reply, new email, or forward the user is a recipient of (bcc included) also carries `^i`. Never `^u`, though the web client marks a new email to oneself unread.
- `mail::check_recipients(to, cc, bcc)` runs before anything goes: someone in any of the three, each a plausible `local@domain` (trimmed), with a short error to show.
- Not sent (the web client sends them): the thread-view op, its `^io_*` marks, repeated draft autosaves, and the opaque token op after each send (payload `[25]`, about 1.5 KB, not protobuf).

## Files and uploads

### Upload (`Session::upload`, `Session::attach`)

Each file goes up before its draft is saved; it needs only the email's id.

1. `POST mail.google.com/_/upload?authuser=0&dcp=asu-n` with headers:
   - `x-goog-upload-protocol: resumable`, `x-goog-upload-command: start`
   - `x-goog-upload-file-name`, `x-goog-upload-header-content-length`, `x-goog-upload-header-content-type`
   - `x-goog-metadata-proto-format: b`
   - Body: unpadded URL-safe base64 of a protobuf (`mail::upload_metadata`): field 1 the email's id, fields 3, 4, 11 varint 0, field 7 the sender's address, field 8 each recipient's.
2. `POST` to the answered `x-goog-upload-url` with `x-goog-upload-command: upload, finalize`, `x-goog-upload-offset: 0`, the file's type, and the bytes. The answer body is a token, used verbatim.

### Slot `[11]` (`SENT_FILES`)

Same list in `OP_CREATE`'s draft, a saved draft, and the send.

| Entry | Shape | Id |
|---|---|---|
| Uploaded file (`mail::uploaded_file`) | `[mime, name, size, null, id, null, 0, null, null, token]` | `f_` + 9 base-36 chars (web: `f_mx96sw2n0`) |
| Inline image | `[mime, name, size, null, cid, null, 1, null, null, token, null, null, null, null, cid]` | `ii_` + 9 base-36 chars |
| Carried file (forward, `mail::carried_file`) | see below | none uploaded |

- An inline image shows in the HTML as `<img src="cid:<cid>">`. The web client sends a `blob:` src with `data-surl="cid:…"`; a plain `cid:` src arrives as an inline image.
- Which images are inline is the core's call, not an argument: in the rendered written part, an `<img>` whose `src` is a `file://` address or an absolute local path (`mail::local_image_path`; not `//host/…`) is uploaded with a fresh content id and its `src` becomes `cid:<cid>`, each file once (`mail::inline_local_images`).
- Before the first upload, `mail::read_local` refuses a path that is not an existing regular file (naming it), and files plus inline images over 25 MB together (`FILES_LIMIT`, Gmail's; a forward's carried files count). Errors are short enough to show.

### Carried files (forward)

Each `fd` attachment entry `fd` of the forwarded email becomes:

```
[fd[0][3][3], fd[0][3][2], fd[0][3][4], fd[0][1], fd[2], fd[0][3][1], 0,
 [fd[4][0], fd[4][1], fd[0][3][5][1], fd[4][2], fd[4][3], null, fd[4][5], null, fd[0][3][5][0],
  null, null, null, null, fd[0][3][5][3]],
 null, null, 1, null, null, null, fd[6]]
```

- An inline image (`fd[0][0]` 0) has `[6]` 1 and `[10]` 0.
- In the forwarded HTML, an `<img>` whose address names it (`attid=<part id>` or `realattid=<cid>`) becomes `cid:<cid>` (`mail::forwarded_images`); any other image stays as it is.

## Draft edit and discard

- `Client::update_draft`, `Client::discard_draft`; engine side `Engine::agent_update_draft`, `agent_discard_draft`, queued as `MailChange::UpdateDraft` and `DiscardDraft`.
- Refused while read-only, with Mail off, or for an id Working does not hold.
- Edit: built as `save_draft` builds it, files included; saved with `OP_EDIT_DRAFT` (the send's slot `[13]`) carrying the message as a draft (draft labels, no kind):
  - new email: `[draft message, null, 1]`
  - reply: `[draft message, answered id, 1, null, [now ms]]`
  - Same id, same thread; afterwards `fd` shows the new subject and body.
- A new email's draft stays a new email and a reply's a reply in its thread; anything else is refused before anything goes.
- Discard: `OP_DISCARD` `[message id]` on the draft's thread. After it the draft is gone from `fd`, and a new email's thread has no emails.
- A reply draft saved, changed, or discarded reads its thread again when that thread is open.

## Body HTML (`mail::body_html`)

Used for new emails, replies, forwards, and agents' drafts.

- Everything inside `<div dir="ltr">`; a new email's signature goes after the text in that same element.
- Never `<p>`: other mail clients draw it with margins.

| `MailBody` | Source | Written as |
|---|---|---|
| `Text` | app composer, reply box | each line its own escaped `<div>…</div>`; empty line `<div><br></div>` |
| `Markdown` | agents | `src/markdown.rs` (below) |
| `Html` | agents | fragment as given, trimmed; of a whole document, the `<style>` elements before `<body>`, then the body's content |

`src/markdown.rs` (CommonMark, tables, strikethrough, `pulldown-cmark`):
- Paragraphs as `<div>`, `<div><br></div>` between blocks; a line break inside a paragraph stays `<br>`.
- `<b>` `<i>` `<strike>`, lists, quotes, code, headings; tables styled inline (clients ignore stylesheets).
- Links only to `http`, `https`, `mailto`, `tel`; else the label stays text.
- Images only from `http`, `https`, or a local file (`file://` or absolute path, sent inline); else the description stays text.
- HTML written in it passes through.

Demo: what the user sends goes through `body_html` too; seeded emails come from the demo's `html_of`, which writes the same way, lists aside.

## Signatures

### Reading (`mail::page_signatures`)

Read with the session's page, so a new session reads them again.

- `w4hJLd` is a JSON string of rich settings; `[0][0]` is a list of `[number, {extension id: value}]`:

| Extension | Entry seen | Holds |
|---|---|---|
| `221494602` | `"105"` | `[[signatures], [picks]]`; signature `[id, null, name, [null, html]]`; pick `[address, id for new emails, id for replies]` (empty id = "No signature") |
| `138780968` | `"61"` | per address `[address, [null, html]]`; used when there are no named signatures |

- Which pick slot is which follows the settings page's order: the live account picks the same signature for both, so no difference was seen.
- The address's own entry wins (signed-in address, compared without case), else the first.
- `MailSignature::text` is `html_to_text` of that HTML, so bold reads as the word.
- Plain settings (`sBEv4c` entry `"p"`):

| Key | Meaning |
|---|---|
| `bx_se` | signature switch, `"1"` on; absent before ever set; off means no signature at all |
| `bx_stw` | "Insert signature before quoted text in replies and remove the "--" line", `"1"` on |
| `sx_sg` | Gmail's plain-text rendering of the default signature (bold as `*word*`); last fallback only (escaped, lines joined with `<br>`). Never send it when rich settings have one, or bold goes out as asterisks. |

- The send-as entry (`cfs`) has an empty slot where its scripts keep a signature; not read.

### Placement (`mail::signature_block`, `SignaturePlace`, `reply_body`)

Taken from recorded signed emails of Gmail's web client.

- Block: `<div><br clear="all"></div>` (the empty first line Gmail's compose opens with; a new email with text replaces it, so has no such line), then `<div><br></div><span class="gmail_signature_prefix">-- </span><br>`, then `<div dir="ltr|rtl" class="gmail_signature">` around the HTML.
- `data-smartmail="gmail_signature"` on the signature div in a new email, not in a reply.

| Case | Where |
|---|---|
| New email | inside the written part's `<div dir="ltr">`, after the text (flags `[42]` `[0, 0, 0, null, 0]`) |
| Reply | end of the quoted part, after Gmail's quote |
| Reply, `bx_stw` on | above the quote in the written part, as `<div><br clear="all"></div><div>…</div>`, no `-- ` line (from Gmail's scripts; not seen sent) |

- A reply is saved as a draft first, then sent. Without the draft, Gmail's server cuts the signature into a body part of kind 3 ("SIGNATURE", drawn gray); with it, the signature stays in the kind-2 quoted part, as in Gmail's own reply.
- A signed new email with text comes back as `[0 text][3 signature][0 </div>]`, exactly as Gmail's own (Gmail's reader draws its own signature gray too).
- Only with `MailReply::signature` or `MailCompose::signature`, and only when the account has one.
- The engine tells `MailSignatures` after the first inbox page that read well, and again when a session gives others (`MailHeld::signatures`; `StopMail` forgets them).
- Demo: Avery has one for new emails and a shorter one for replies, told with the first inbox, added with `signature_block`, plain text under `-- ` in `MailMessage::text`.

## Engine mail state

- `Engine::load_mail` holds each mailbox's threads with the pages read. `LoadMail { more }` reads the next page and appends without repeats.
- The first inbox `LoadMail` shows `mail.json` (`cache::MailCache`, the inbox's first page) before Gmail answers, and starts the watch.
- Watch: the inbox's first page every 60 s, merged over older pages held; `MailThreads` only when it changed. A failure is told once until a read works again.
- `MailUnread`: from the `^i` label row of any list answer, when it changed.
- `MailLabels`: from the label rows of any list answer (the first included), when a label or count changed.
- `MailFolderUnread(Arc<Vec<(Mailbox, u32)>>)` replaces the built-in folder counts when they change. The inbox watch refreshes them even when the folders are closed.
- `MailIncoming`: from `mail::Arrivals` (unread, newer than the first load, once per newer message).
- Every failure is `Event::MailFailed`, never `SignedOut` (Chat may still work), except the sign-in page rule in `session.md`.
- `StopMail` aborts the watch, forgets what is held (labels included; answers on the way are dropped by a generation number), and closes the session. `mail.json` stays.
- `Core::fetch` sends `mail.google.com` URLs through `mail::Client::fetch`; only image bytes go in the image cache.

## Engine writes

App commands: `MarkMail`, `ArchiveMail`, `TrashMail`, `RestoreMail`, `ReplyMail`, `ComposeMail`.

- Each shows its change at once (held lists, open thread, `MailUnread`, label counts), then writes, then answers `MailWritten(Ok(()))`.
- A failure puts back what it changed, tells it again, and answers `MailWritten(Err(..))` with a safe text.
- A sent reply reads its thread again (`MailMessages`) and marks the thread as the user's own for `mail::Arrivals`, so it never counts as new mail.
- A new email: the engine mints its thread id when the command comes (so `Arrivals` knows it as the user's own, never `MailIncoming`). After the send, `Engine::show_composed` reads the held lists it belongs in (Sent, All Mail, and the inbox when the user is a recipient); lists never asked for stay unread.
- `mail::reply_recipients` (exported) gives a reply's `to` and `cc` as Gmail's Reply and Reply all do.
- Archive keeps the thread it took out (`MailHeld::archived`), so moving it back puts it in at once, in time order. With no copy held anywhere, the inbox is read again right after the write.
- Trash moves the thread out of ordinary lists and into a held Trash list in time order. After success the engine rereads the held inbox, Trash and searches. Spam, Trash and searches alone never establish membership in All Mail for an optimistic move into the inbox, Starred or a user label.
- `RestoreMail` moves the thread out of the source list and into held Inbox, All Mail, Starred if starred, and other known lists. Spam and Trash list summaries supply the ordinary labels on each message. Unread counts move with the thread. A failure restores the lists and counts. After success, Gmail resolves search results and any unknown memberships.
- `mail_restore` (Trash) and `mail_not_spam` (Spam) take exact thread ids, one or a list. Both use the same write queue and label change as the app. Neither reports spam or permanently deletes mail.

### `mail::Changes` overlay

- Keeps each change (read, unread, archived, trashed, restored, starred) and lays it over every list answer asked for before Gmail had it: its threads, and the inbox count when the answer is the inbox's.
- Another list’s inbox count, user label counts and built-in folder counts are left out until a later answer.
- So a write made before the first network inbox answer, or racing a poll, still ends with the right threads and counts.
- No overlay for labels.
- Forgotten 2 minutes after Gmail had them, or at once when refused.

### Agent-only writes (no `Command`)

| Engine method | Does |
|---|---|
| `agent_star`, `agent_label` (`^x_…` only) | shows at once (`MailThread::starred`, held Starred and label lists, label unread counts when certain), put back on failure, touched lists read again after |
| `agent_draft(MailDraft)` | saves a new email or reply in Drafts; answers the draft id (`msg-a:r…`); holds what its send needs in `MailHeld::drafts` (built message, thread, answered id, to, cc, bcc) |
| `agent_update_draft` | replaces a held draft in Gmail and in memory (same id, same thread) |
| `agent_discard_draft` | discards in Gmail and forgets it |
| `agent_send_draft` | sends exactly as last saved; answers `MailDraftSent` (to, cc, bcc, thread); forgotten on success, kept on failure |
| `agent_forward` (`MailChange::Forward`) | mints the new thread id; `Client::forward`; then compose's follow-up reads (`show_composed`, user's own for `Arrivals`); answers the new thread's id |

- Held drafts live in memory through `StopMail` until Working restarts; after that the draft is still in Gmail's Drafts for the user to send there.
- Saving, updating, discarding or sending a draft refreshes the held Drafts list.
- Update and discard keep the held draft as it was when Gmail does not take the change.

## Deadlines and connections

- `READ_TIMEOUT` 20 s for `bv`, `fd`, and the page a session opens with (bounds the whole open once). `WRITE_TIMEOUT` 30 s for `s`.
- A timeout answers "Gmail did not answer in N s" (a list then answers `MailFailed`), never an endless Loading.
- The client pings idle HTTP/2 connections every 20 s and drops pooled ones after 60 s idle, so a request is not sent on a connection the network dropped.
- Reads run each in their own task, never behind a write or another read. Only opening a session (the page load, or again after a 400/401) holds the others.
- `WORKING_TRACE=1` logs each call's kind and milliseconds (`Gmail bv: 284 ms`) and the open's time, never content.
- Page size 50, as the web client asks.

## Command answers

- `LoadMail`: `MailThreads` (even when nothing changed; a `more` with nothing older, or with the next page already on its way, answers what is held at once, `MailList::next_read`) or `MailFailed`.
- `OpenMail`: `MailMessages` or `MailFailed`.
- Each write: `MailWritten`.
- Signed out (`wait_for_session`): reads answer `MailFailed("Sign in to start.")`, writes `MailWritten(Err(..))`.
- `StopMail` is the exception: answers on their way are dropped, since the app forgets every list and request with it.
- Writes run one at a time through `Engine::mail_writer`, in command order. Each answers its `MailWritten` (and a reply its `MailMessages`) before the next starts. A refused command (read-only, Mail off) is queued too, so its answer keeps its place.
- Demo: answers each command at once, in order. Its `ComposeMail` puts a thread from Avery on top of Sent (and the inbox, read, when Avery is a recipient), refuses no recipient or a wrong address with the real client's text, and the workspace person who is the first recipient answers once, 15 s later.
- Demo: lists an email's `files` as its attachments (name, type, size from the file, opened from disk).

## Live checks and the probe

- The read-only probe requests the first page of each built-in folder and category alongside the inbox.

- Live checks of a change run only on the test thread `Working write capture` or on a new thread sent to the signed-in address.
- A reply, new email, or draft goes only to the signed-in address. New-email subjects: `Working compose check`, `Working signature check`, or `Working MCP mail check`.
- A bcc or forward check may also send to the user's own other address, with subject `Working MCP mail check` or as a forward of the test thread.
- `WORKING_PROBE_MAIL_WRITE=1` drives the probe's mark and archive steps on the test thread.
- With `WORKING_MCP_PORT` too, it runs through the mail MCP tools: star and unstar on the test thread; a reply draft there saved and sent (only when it goes to the signed-in address alone); a new-email draft to the signed-in address saved and sent (subject `Working MCP mail check`).
- The probe prints counts and step names only.
