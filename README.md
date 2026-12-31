<br/>
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="logo/icon-dark.png">
    <img src="logo/icon-light.png" width="128" alt="Working app icon">
  </picture>
</p>

<h1 align="center">Working</h1>

<p align="center">Google Chat, Gmail, Calendar, and Meet in one desktop app for macOS, Linux, and Windows.</p>

<p align="center">
  <img src="docs/screenshots/google-chat.png" width="900" alt="Working in the Google Chat layout: the sidebar with its sections beside the Product launch space, showing a link preview of the new landing page with a reaction">
</p>

---

Working is a native Rust app that puts Google Chat, Gmail, Calendar, and Meet in one window, for the Google account you sign in with. No browser tabs, no wrapped web pages.

- **Opens instantly.** A local cache paints the last state before the network answers.
- **Stays live.** Chats update through Google's realtime stream.
- **Behaves like a desktop app.** Unread badge, system notifications, keyboard first, light and dark.

Working is an independent project. It is not affiliated with or endorsed by Google.

## A look around

Pick the layout that fits how you work, switch any time in Settings, and keep Calendar, Meet, and Mail a key away.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/messages.png" alt="Messages layout: every chat in one list with previews, beside the open conversation"><br><b>Messages.</b> Every chat in one list with previews, beside the conversation. Or keep the Google Chat sidebar you already know.</td>
    <td width="50%"><img src="docs/screenshots/rail.png" alt="Rail layout: tabs with unread counts, the chat list, and a bot conversation with cards"><br><b>Rail.</b> People, Groups, Spaces, and Apps one click away, with unread counts on each.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/calendar.png" alt="The Calendar week view with an event card offering Join with Google Meet and a Going? reply"><br><b>Calendar.</b> Google Calendar in the same window: day to year views, event cards with Join and going or not, and an editor for new events.</td>
    <td width="50%"><img src="docs/screenshots/meet.png" alt="The Meet view: a day's meetings beside the field that joins with a code or nickname"><br><b>Meet.</b> The day's meetings, a field to join with a code or a link, and new meetings in a click.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/mail.png" alt="The Mail view: the Inbox list beside the reading pane, where the email New beans in the kitchen shows its photo of a coffee grinder and a bag of beans"><br><b>Mail.</b> Gmail in the same window: the thread list beside the open email, rendered as it was sent.</td>
    <td width="50%"><img src="docs/screenshots/mail-labels.png" alt="The Labels browser open over the Inbox: a filter field above the label tree with each label's color and unread counts"><br><b>Labels.</b> Your own Gmail labels as a tree with their colors and unread counts, filtered as you type.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/filters.png" alt="The People filter chip and the sort menu open over the chat list"><br><b>Find people fast.</b> Filter to just people, groups, spaces, apps, or unread, then sort by recent or A to Z.</td>
    <td width="50%"><img src="docs/screenshots/themes.png" alt="Theme picker previewing Ayu Dark, with Working Dark marked as the current theme"><br><b>28 themes.</b> Ayu, Catppuccin, Dracula, Tokyo Night, and more, previewed live with ⌘⇧T.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/settings.png" alt="Settings open on the density and layout options"><br><b>Make it yours.</b> Layout, message style, sidebar side and width, auto-hide: all a click away.</td>
    <td width="50%"><br><b>Try it without an account.</b> These screenshots come from demo mode's made-up workspace. Run <code>just demo</code> to explore every feature before you sign in.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/windows.png" alt="Working on Windows in the Ayu Dark theme: the Google Chat sidebar beside a chat showing a photo of a bowl of ramen"><br><b>On Windows.</b> The same app, with the window buttons where Windows puts them.</td>
    <td width="50%"><img src="docs/screenshots/linux.png" alt="Working on Linux in the Messages layout: the chat list beside the Coffee chat space, where a photo of fresh coffee beans gets a reply"><br><b>On Linux.</b> An AppImage for x86_64 and Arm64, with color emoji on every distribution.</td>
  </tr>
</table>

## Features

- **Every conversation in one place.** DMs, groups, spaces, and apps, with Mentions and Starred views across all of them.
- **Four layouts.** Google Chat's sidebar, a Messages-style list with previews, a Rail of categories, or an IRC-style list of names with an aligned, monospaced message style to match.
- **Fast.** A disk cache paints the last state on launch, and `Cmd+K` jumps to any conversation.
- **Full conversations.** Formatted text, threads, quotes, edits, reactions, cards, attachments, and read receipts.
- **Format as you write.** Bold, italic, strikethrough, lists, and code, from a bar or from the keyboard.
- **Gmail in the same window.** `Cmd+4` opens [Mail](#mail).
- **Calendar and Meet in the same window.** `Cmd+2` opens Google Calendar, `Cmd+3` opens Google Meet. The event editor makes new events and changes existing ones.
- **Calls in their own window.** On macOS: voices through the system's own voice processing, cameras, screen sharing both ways, and the call's chat. On Linux and Windows, meetings open in your browser.
- **Voice messages.** Play, pause, scrub, and download audio right in the conversation. Click the speed to cycle through 1×, 1.5×, and 2×.
- **Media viewer.** Images, video, PDF, and text files open inside the app, including files kept in Google Drive.
- **Notifications and presence.** System notifications for messages, new mail, and event reminders, an unread badge, do-not-disturb schedules, and a custom status.
- **Rewrite a draft.** `Cmd+Shift+R` rewrites your message through the Claude Code, Codex, or Pi CLI you already have.
- **28 themes and your own fonts.** One theme for light, one for dark.
- **English and Brazilian Portuguese.** Working follows your system language. To choose another, open **Settings › Appearance › Language** and restart Working. Dates and Google requests follow that choice. Your system still sets the 12- or 24-hour clock.
- **MCP server.** Optional and local, with a switch for each group of tools: see [MCP server](#mcp-server).
- **Updates itself.**

Shortcuts are written the macOS way; on Linux and Windows, Ctrl takes the place of Cmd.

### Turning features off

Settings opens on Features, with a switch each for Calendar, Meet, and Mail. A feature that is off is gone everywhere:

- its view, buttons, and number key
- its notifications, and for Mail its count in the Dock
- its MCP tools, whatever their own switch says

With Mail off, Working does not read Gmail. With Meet off, meeting links open in the browser.

Under Layout, **View buttons** shows or hides the Mentions and Starred buttons.

## Mail

Mail is Gmail through the session you signed in with. There is no second sign-in, and no Gmail API key or OAuth app to set up.

- **Mailboxes.** Inbox, Starred, Sent, and All mail.
- **Labels.** The Labels control, or `Cmd+L`, opens your own labels as a tree with their colors and unread counts, filtered as you type.
- **Search.** Takes the same queries as Gmail's search box.
- **Reading pane.** Beside the list when the window is wide enough, in its place when it is not.
- **Emails as sent.** HTML renders in the system web view, in the theme's colors where the email sets none. Scripts, frames, and forms never run; links open in your browser.
- **Light or dark emails.** A switch on an email shows every HTML email on the other background (light under a dark theme, dark under a light one). Working remembers it.
- **Attachments.** Play audio in the email or open other files in the media viewer.
- **Writing.** `c` or **New email** opens a form with To and Cc as chips, suggested from the people directory. **Reply** and **Reply all** open a box under the last email. `Cmd+Enter` sends.
- **Signature.** Your Gmail signature goes under the body, with a button to leave it out.
- **Rewrite.** `Cmd+Shift+R` rewrites the body, as it does a chat message.
- **Archive and unread.** Archive from the Inbox with an Undo bar, and Mark as unread. Opening a thread marks it read.
- **New mail.** The inbox's first page shows from disk before Gmail answers. Working checks the inbox every minute, notifies for each unread email that arrives, and counts unread inbox threads in the badge.

The Mail view does not forward, star, label, or delete. An agent you allow can forward, star, and label through the [mail tools](#mcp-server). `just run-readonly` refuses every change.

What differs on each system: [docs/platforms.md](docs/platforms.md#mail).

## Install

Download a build from the [Releases](https://github.com/felipefdl/working/releases) page, then sign in with Google on the welcome screen.

| System | Install |
|---|---|
| macOS 13 or newer on Apple silicon | `brew install --cask felipefdl/tap/working`, or the `_arm64.dmg` |
| Linux | The `.AppImage` for your architecture: `chmod +x`, then run it |
| Windows | The `-setup.exe` for your architecture |

- **Linux** needs GTK 3, WebKitGTK 4.1, libsoup 3, and an X11 or XWayland session.
- **Windows:** the installer is not code-signed, so SmartScreen warns: choose **More info**, then **Run anyway**.

Requirements, known limits, shortcuts, and file locations for each system are in [docs/platforms.md](docs/platforms.md).

## MCP server

Working serves one MCP server, named `working`, so agents on your computer can work with your Chat, Gmail, Calendar, and Meet. Every tool and what it does is on the [MCP server page](https://felipefdl.github.io/working/mcp/).

### Set it up

1. Open Settings, then **Agents**.
2. Turn on the tool groups you want. Each one is off until you turn it on.
3. Choose **Add to an agent** and copy the setup for Claude Code, Codex, Grok, Pi, omp, Hermes, OpenClaw, or Antigravity. It works for every project.

### Address and token

- **Address.** `http://127.0.0.1:3021/mcp` by default, for this computer only. The Address row's **Change** button sets the address and port; an address such as `0.0.0.0` shares it with your network.
- **Token.** Every request carries the token from the `mcp-token` file beside the settings, as a bearer header or as one more path segment (`/mcp/<token>`). Settings copies the link and the token.
- **Web pages.** Requests from web pages are refused, on any address.
- **Off groups.** The server lists and runs only the tools of groups that are on. With every group off, it does not listen.
- **Off features.** Calendar, Meet, and Mail tools also need their feature on: see [Turning features off](#turning-features-off).

### Tools

| Tool group | Read | With the write switch on |
|---|---|---|
| Chat | `inbox`, `recent_activity`, `find_conversations`, `read_conversation`, `search_messages` | **Let agents send messages:** `send_message` |
| Mail | `mail_inbox`, `mail_search`, `mail_read_thread`, `mail_html`, `mail_eml`, `mail_labels`, `mail_attachment` | **Let agents send and change mail:** `mail_send`, `mail_reply`, `mail_forward`, `mail_draft`, `mail_send_draft`, `mail_discard_draft`, `mail_archive`, `mail_mark`, `mail_star`, `mail_label` |
| Calendar | `calendar_list`, `calendar_events`, `calendar_get_event` | **Let agents change events:** `calendar_create_event`, `calendar_update_event`, `calendar_delete_event`, `calendar_respond` |
| Meet | `meet_upcoming`; `meet_call` for the call you are in on macOS | **Let agents act in Meet:** `meet_create_meeting`; in that call, `meet_call_mute`, `meet_call_camera`, `meet_call_hand`, `meet_call_say`, `meet_call_admit`, `meet_call_deny`, `meet_call_notes`, `meet_call_leave` |

### What to know before you allow writes

- **Writes are real.** A chat message or an email reaches its recipients at once, as you.
- **Reading changes nothing.** Chats and mail stay unread.
- **Replies go where Gmail's would.** `mail_reply` addresses an email the way Reply and Reply all do; the agent does not pick the recipients.
- **Drafts wait for you.** `mail_draft` saves to your Gmail Drafts. `mail_send_draft` and `mail_discard_draft` act on it until Working restarts; after that, send or discard it in Gmail.
- **Labels must exist.** `mail_label` puts on and takes off labels you already have; create new ones in Gmail.
- **Attachments.** Files go by absolute path on your computer, 25 MB together at most.
- **Saved files.** `mail_attachment`, `mail_html`, and `mail_eml` save into Working's own folder, which Working empties when it starts. `mail_attachment` and `mail_eml` refuse files over 25 MB.
- **Read-only runs.** Under `just run-readonly`, every tool that sends or changes something refuses.

## Build from source

You need Rust 1.101.0 or newer, `protoc`, CMake, libclang (and NASM on Windows x64), and [just](https://github.com/casey/just). Each system's packages are listed under [build prerequisites](docs/platforms.md#build-prerequisites).

```bash
git clone https://github.com/felipefdl/working.git
cd working
just run
```

| Command | What it does |
|---|---|
| `just run` | Build optimized and run |
| `just demo` | Run with a made-up workspace: no sign-in, nothing leaves the computer |
| `just run-readonly` | Run without writing anything to the Google account |
| `just check` | Quality gate: format, lints, supply chain, tests |

The app is `crates/app` (GPUI). The Google Chat protocol and realtime stream, the Gmail and Google Calendar clients, the cache, and the MCP server are in `crates/core`.

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

[MIT](LICENSE.md)
