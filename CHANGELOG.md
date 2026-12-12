# Changelog

What changed in each release of Working, newest first, written for the people who use it. The app shows this file in its What's New dialog, so it keeps one shape: a `## <version> - <YYYY-MM-DD>` heading for each release, then one `- ` line for each change. A change may start with a short `**title.**` in bold; the rest is plain text, with no other Markdown.

## 0.27.0 - 2026-12-12

- **Calls are built into Working on macOS.** A Meet call no longer runs Google's web page inside the window. Working connects to the meeting itself and draws the people, who is speaking, the shared screens, and the chat. Closing the window leaves the meeting at once.
- **Better sound.** Your voice goes through the system's own voice processing, which takes the call's sound and the room's noise out of the microphone. Microphone mode in the Audio and camera panel opens the system's choice of Standard, Voice Isolation, or Wide Spectrum. The call follows your headphones as they connect and go.
- **Shared screens are sharp, and you see all of them.** A shared screen is drawn at its full size, and when two people share at once their screens sit side by side.
- **Let people in from the call.** Someone who asks to join shows in a line above the call with Admit and Deny, and in a notification while the call is behind another window.
- **Choose your camera, and how it starts.** The Audio and camera panel lists your cameras. Settings, Calls has three choices: off when a call starts, on when a call starts, or always off, which removes the camera button.
- Open in browser, in the call's top bar, moves the meeting to your browser for anything the window does not have.
- On Windows, meetings now open in your browser, as on Linux. The call window is on macOS only.
- Agents can act in the call you are in: read who is there and the chat, mute, turn the camera on or off, raise your hand, write in the chat, let people in, and leave. Acting needs a new switch in Settings, Agents: Let agents act in Meet. Making a new meeting now needs that switch too.

## 0.26.0 - 2026-12-10

- **Working reaches Google the way your browser does.** Chat, Mail, and Calendar now connect as the same browser the app's own sign-in and Meet windows are: Safari on macOS and Linux, Edge on Windows. Before, they connected as a different browser than those windows. You stay signed in.
- When Gmail or Calendar cannot open, Working now says so for that one, and keeps you signed in to the rest.

## 0.25.0 - 2026-12-09

- **One search field in Mail.** While Mail is open, the search field at the top of the window searches your mail. Mail's own search field is gone, and Find goes to the one at the top.
- **The event card opens beside its event.** In Calendar, the card of an event you click now sits next to the event instead of covering it, and stays inside the window.
- **Closing a call leaves the meeting at once.** Closing a call window now tells Meet you left. Before, the others could keep seeing you in the meeting for a while.
- Times of day read the same way everywhere, such as 11 AM – 12 PM.
- In the Messages layout, New chat sits apart from the buttons that open Mentions, Starred, Calendar, Meet, and Mail, and the Unread filter shows a dot when something is unread.
- The pictures of who read a message sit beside the message instead of over its corner.
- Your own messages have a blue tint in the Working Dark and Working Light themes.
- Initials on a colored picture are white in every theme, so they read on light themes too.
- Menus, dialogs, and panels fade in.
- In Settings, the layout and message style previews mark your choice with their border alone, and each section keeps its own scroll position.
- In Mail, Move to Trash is set apart from Mark as unread and Archive.

## 0.24.0 - 2026-12-09

- **Agents can do what you do in the app.** With sending allowed, an agent connected to Working can now edit and delete your messages, react, star, forward, quote in a reply, press card buttons, mark a conversation read or unread, and start a Meet in a conversation. It can pin, mute, hide, block, leave, and move conversations, manage sidebar sections, start chats and spaces, add and remove members, change roles and space details, and set your presence, status, and Do Not Disturb.
- **More for agents in Mail and Calendar.** An agent allowed to change mail can move threads to the Trash. One allowed to change the calendar can set everything the event editor has: out of office and focus time, repeating, busy or free, visibility, color, and the notification.
- A code block followed by more text is now sent the way Google Chat itself sends it.
- On macOS, Copy, Cut, Paste, and Select All now work inside an email.
- Menus, popovers, and tooltips can reach past the edge of the window.

## 0.23.0 - 2026-12-06

- **Mark as unread from a message.** The More menu of a message has Mark as unread: the conversation is unread from that message on, and the New line moves above it. It stays unread while you keep the conversation open, also when new messages arrive, until you write in it, leave and come back, or mark it as read.
- Mark as unread on the conversation you have open now shows the New line and keeps the conversation unread when a new message arrives. Before, the next message marked it as read again.

## 0.22.0 - 2026-12-04

- **Formatted emails from agents.** An agent connected to Working now writes an email in Markdown or in its own HTML, so bold, lists, links, and tables arrive formatted. Emails you write in the app are sent as before. An agent set up for the earlier plain text argument is told to use the new one.
- **Files and pictures from agents.** An agent can attach files from this computer to an email, a reply, a forward, or a draft, up to 25 MB together, and show a picture inside the email.
- **Forwards keep their files.** An email an agent forwards now goes with its attached files and the pictures inside it.
- **Agents' drafts.** An agent can change a draft it saved instead of saving another one, and discard a draft.

## 0.21.0 - 2026-12-03

- **Links in chat messages.** Choose Insert link in the formatting bar to give an address a label. To change a link before sending, put the cursor inside it and open Insert link again. The address is selected so you can type over it.

## 0.20.0 - 2026-12-03

- **Drafts.** What you type in a conversation or a thread and do not send is kept when you switch to another conversation, and when you quit and reopen the app. The conversation shows Draft and the text in the Home and Messages lists until you send or empty it. Drafts stay on this computer: they do not show in Google Chat on the web or on your phone.
- **Deleted messages.** A deleted message now leaves the line "Message deleted by its author" where it was, as Google Chat shows it. Before, it was missing from the conversation.
- In a call where someone shares their screen, the pictures at the top of the call window could show only you. A person is now left out only when the tile is the shared screen itself.

## 0.19.1 - 2026-12-02

- **A call's microphone after it is unplugged.** When the microphone in use was unplugged during a Meet call, the microphone button could keep showing it as on while nobody heard you, and pressing the button did nothing. The button now shows the microphone as off, and the app asks Meet to use another microphone, by itself and when you press the button.
- On Windows, an email scrolled partly out of the Mail reading pane no longer draws over the thread's subject, the Mail toolbar, and the top of the window.

## 0.19.0 - 2026-12-02

- **A menu on the conversation's title.** Click the title of a conversation to search in it, see its members, add people, name a group chat, start a new chat with the same person, turn history on or off, copy its link, and reach what the right-click menu of the list already had: mark as unread, pin, mute, notifications, leave, hide, block, and delete.
- **Members and space details.** View members lists everyone in a conversation with their email. In a space you manage, change a member's role between Owner, Manager, and Member, remove a member, and add people. Space details shows the name, description, and guidelines, and lets you change them where the space allows it.
- **Search in one conversation.** Search in this chat puts the conversation in the search field as a chip, and the results come only from it. Backspace in the empty field, the chip's close button, or Escape goes back to searching everywhere.
- **A menu on each sidebar section.** In the Google Chat layout, right-click a section's header, or use its menu button, to create a space, create a section of your own, rename or delete one, choose its sort order, and move it up or down. The order is the one Google Chat keeps, so it follows you to the web, and a section with no conversations still shows.
- **Create a space.** Give it a name, an emoji if you like, and the people to add.
- **Editing a message keeps its mentions and formatting.** Before, saving an edit turned mentions into plain text and dropped bold, italic, strikethrough, code, and bullets. Underline and formatting inside a word, which the composer cannot show, stay on the parts of the message you did not change.
- Pin, hide, block, and delete now say so when Google Chat refuses them. Before, a refused change looked like it had worked.

## 0.18.0 - 2026-12-01

- **See who is in a call.** In a call on macOS and Windows, the top of the call window shows a round picture of each person Meet has on screen. Whoever is speaking gets a ring and a soft glow around their picture. When the window is too narrow for everyone, a count says how many more there are.

## 0.17.0 - 2026-11-30

- **Audio settings in a call.** In a call on macOS and Windows, a new button beside the microphone opens an Audio panel (Ctrl+Cmd+A, or Ctrl+Alt+A on Windows). Pick the microphone, pick the speaker where the system lets an app choose one, and turn echo cancellation, noise suppression, and automatic volume on or off. A change applies during the call and is kept for the next one.
- On macOS, a call with echo cancellation off sends the microphone as it is, which sounds clearer on headphones. Turning it off takes about three seconds, and the panel says so while the microphone switches.

## 0.16.0 - 2026-11-29

- **Cmd+W closes the window.** On macOS, Cmd+W closes the window in front, and Close Window is in the Window menu. Working keeps running: click its Dock icon or press Cmd+0 to get the main window back.
- **The main window comes back where you left it.** On macOS, opening the main window again after closing it shows the conversation or view it had, instead of Home.
- On macOS, Cmd+W in a call asks before it closes the window, since closing it leaves the call.
- On macOS, Cmd+M now minimizes the window while the main window has the keyboard. Before, it did nothing there.

## 0.15.0 - 2026-11-27

- **Go to the message a reply quotes.** Click the quote in a message to scroll to the message it quotes, which gets a ring around it for a moment. It works for a message far up the conversation too: Working loads that part of the conversation, and Jump to latest takes you back.
- A message you jump to from Find or from a search result has a ring around its bubble instead of a colored band across the row.

## 0.14.0 - 2026-11-25

- **Keys for the call's buttons.** In a call on macOS and Windows, every button of the bar has a key: Cmd+D for the microphone, Cmd+E for the camera, Ctrl+Cmd+H to raise your hand, Ctrl+Cmd+C for the chat, Cmd+Shift+S to share your screen, and Cmd+Shift+H to leave. On Windows, Ctrl takes the place of Cmd, and the hand and the chat are Ctrl+Alt+H and Ctrl+Alt+C. Hold the pointer over a button to see its name and its key beside the bar. Meet's own shortcuts are off while Working draws the buttons, and work as before in WebUI.
- **Get the main window back during a call.** On macOS, a call window shows an Open Working button while the main window is closed, and Working in the Window menu (Cmd+0) opens it too.
- On macOS, a shortcut such as Cmd+Shift+L no longer opens a second main window, which left menus and pictures in the first one not responding.
- On macOS, a shortcut pressed in the call window now does its work in the main window: Cmd+K opens the quick switcher there, for example. Before, it only brought the window forward.
- What's New opens once after an update again.
- A non-breaking space after a link is no longer taken as part of the link.

## 0.13.0 - 2026-11-25

- **Google Drive files open in the app.** A PDF, picture, video, sound, or text file kept in Drive opens in the media viewer, like a file uploaded to the chat. Docs, Sheets, Slides, and Forms still open in your browser, and so does a file Drive does not hand over.
- **Open a file in its own app.** The media viewer has a button that opens the file in the app your system uses for it, such as Preview for a PDF.
- **File chips show the kind of file.** A document, picture, video, sound, spreadsheet, or archive has its own icon, in chats and in Mail. A file that opens in your browser has a small mark after its name.
- The media viewer's buttons say what they do while the pointer is on them.

## 0.12.0 - 2026-11-24

- **Forward a message.** Choose Forward message in a message's More menu, pick a conversation, and send it there, with a note of your own if you want one. A forwarded message shows the conversation it came from.
- **Reply in thread in direct messages and group chats.** The Reply in thread button shows wherever Google Chat has threads turned on, not only in spaces, and has a spool icon as in Google Chat. It no longer shows in spaces that have threads turned off.

## 0.11.1 - 2026-11-24

- What's New shows each release as a plain list, without a box around every change.

## 0.11.0 - 2026-11-24

- **See who reacted.** Hold the pointer over a reaction under a message to see the people who reacted with it.
- **What's New.** This list of changes opens once after an update, and any time from What's New in the app menu or the version at the bottom of Settings.

## 0.10.1 - 2026-11-24

- **Agents can mention people.** An @all, or an @ followed by a member's full name, in a message an agent sends is a real mention now and notifies the person. Before, it arrived as plain text. A name that two members share mentions neither of them.

## 0.10.0 - 2026-11-24

- **Edit your last message with Up.** Press Up in an empty message box to change the newest message you sent in that conversation. A thread's message box takes your newest reply in that thread. With text or files in the box, Up moves the cursor as before.
- Spaces moved over from Google Chat's older threading show their messages and threads. They showed "No messages yet".
- Rewrite leaves a chat draft alone when it holds only mentions, slash commands, and links, and sends it as it is.

## 0.9.0 - 2026-11-24

- **Rewrite skips drafts that need no rewriting.** A draft that is blank or only links is not rewritten: the Rewrite button does nothing, and Always rewrite sends it as it is. With Always rewrite on, start a draft with ! to send it as written, without the mark.
- The mention menu offers @all in group chats. It listed @all only in named spaces, so a group chat sent it as plain text.

## 0.8.0 - 2026-11-24

- **Agents can save emails as files.** An agent with the Mail tools can save each email of a thread as an HTML page that looks as the email does in Gmail, under who wrote it, to whom, and when, or as an .eml file that is the email exactly as it was sent. Before, an agent read emails only as plain text, so it had nothing to print when asked for a PDF of one.

## 0.7.0 - 2026-11-23

- **One server for agents.** Agents connect to one server, named working, at /mcp, in place of one server for each of Chat, Mail, Calendar, and Meet. The Chat, Mail, Calendar, and Meet switches in Settings pick the tools it offers, so you set an agent up once and it follows the switches. The server's address and port (127.0.0.1:3021 until you change them) are set in a dialog in Settings. The older addresses, one for each product, are gone: set up again any agent that used them.
- **Add to an agent.** Settings copies the setup command for Claude Code, Codex, Grok, Pi, omp, Hermes, OpenClaw, or Antigravity.

## 0.6.0 - 2026-11-23

- **Rewrite reads the conversation.** Rewrite sends the conversation's latest messages with your draft and writes in the conversation's language, unless your instructions or the draft ask for another. A switch in Settings turns this off.
- **A model and an effort for Rewrite.** Each Rewrite tool keeps its own model and effort in Settings. Both start at Harness default, which leaves the choice to the tool.
- Starting a chat with two or more people works. Before, Start chat did nothing for a group.
- A new chat opens at once, before Google answers. A message you send meanwhile goes out as soon as the chat exists.
- A long list item in a message wraps instead of running past the edge.
- Tab stays inside an open dialog, such as Settings, a picker, or the event editor, and no longer reaches what is behind it.
- The Mail labels list opens under its selector, not beside the sidebar. Up and Down move through the labels while it is open.

## 0.5.0 - 2026-11-23

- **About Working.** About Working in the app menu opens a card with the app's version and a link to its repository.
- **Layout and message style pickers.** Layout (Cmd+Shift+L) and Message Style (Cmd+Shift+M) in the app menu list their choices as the color theme picker does: the highlighted one previews in the window, Enter saves it, and Escape puts the saved one back. On Linux and Windows, Ctrl takes the place of Cmd.

## 0.4.1 - 2026-11-22

- **The next thread opens after Move to Trash.** Moving a thread to the trash from the Mail reading pane opens the neighboring thread. Before, it left the pane empty. The pane closes only when the list has no other thread.
- Do not disturb in the IRC list is drawn as it is on an avatar, a red dot with a white bar. A plain red dot read as an unread mark.

## 0.4.0 - 2026-11-22

- **Move a Mail thread to the trash.** The Mail reading pane has a Move to Trash button where its close button was. Escape, and Back in a narrow window, still leave the thread.

## 0.3.1 - 2026-11-22

- When Google stops accepting the sign-in for Gmail or Google Calendar, the app goes to the welcome screen and says why. Before, it stayed open with chats and an error inside Mail, Calendar, and Meet.

## 0.3.0 - 2026-11-21

- **One unread filter in every layout.** Unread is one toggle that combines with the filters for people, groups, spaces, and apps in all four layouts. Each filter shows where the unread conversations are: a count on a Rail tab, on a Google Chat section header, on the Messages toggle, and in the IRC filter menu.
- **Mention marks.** A conversation whose unread messages mention you shows @ in place of the unread dot, also when the mention came while the app was closed.
- **Muted conversations.** A muted conversation shows a mark and counts as unread only once it mentions you, as in Google Chat on the web. It is listed last in its section of the Google Chat sidebar and last of its kind in the IRC list.
- **A New line where the unread messages start.** A conversation you open unread shows a New line above the first message you have not read and opens scrolled to it. The line says when what follows mentions you, and it stays in place until you write. A thread's panel has its own.
- **Counts for new replies and new messages.** A thread's footer says how many of its replies are new (3 replies, 2 new). A message that arrives while you are scrolled up shows a pill over the list with the count: click it, or scroll to the end, to clear it.
- **Changes to the lists.** In the Google Chat layout, the sidebar scrolls to the open conversation, keeps unread and open conversations in sight past Show all, and counts unread on its section headers. In the IRC layout, Mentions, Starred, Calendar, Meet, and Mail are the first rows of the list. In the Rail layout, the first tab is All, and Mentions and Starred take a number key from their tabs.
- **More Mail tools for agents.** An agent you allow can save a new email or a reply in Gmail's Drafts and send it later, forward an email, add Bcc, star threads, change your labels, read attachments, and page through older threads. A change to a thread Gmail does not have is refused, not reported as done.
- A number key that opens Home, Mentions, Starred, Calendar, Meet, or Mail scrolls the list to that view's row, also when the view is already open.
- List columns under 300 pixels wide stay readable: the Messages and Rail headers fit on one line, and rows put the name beside the time and the preview beside the marks.
- The one-line filter opens its menu under the line, not over the label you clicked.
- Scrolling to either end of a conversation loads older or newer messages at once. Before, they loaded one scroll late.
- A message's hover toolbar goes away when the pointer leaves the message, also after a scroll.
- Every tab of the Rail stays whole in a short window. The Calendar, Meet, and Mail buttons under the tabs cut off the last one.
- A message's time keeps up while its conversation stays open. It no longer stays at now.

## 0.2.0 - 2026-11-19

- **Mail.** Gmail in the same window, with the sign-in you already have. It has Inbox, Starred, Sent, All mail, your labels, and Gmail's search, shows HTML emails as they were sent, writes replies and new emails with the signature set in Gmail, archives with Undo, and marks threads read or unread. Rewrite works on a reply or a new email. A switch on an email shows every HTML email on the other background, light or dark. New mail posts a notification and adds to the unread count.
- **Event reminders.** A notification arrives when an event's reminder time comes, as Google Calendar sets it.
- **Features in Settings.** Calendar, Meet, and Mail each have a switch that turns the whole feature off: its view, buttons, notifications, and agent tools. While Mail is off, the app does not read Gmail.
- **A server for each product's agent tools.** Agents connect to a separate server for each of Chat, Mail, Calendar, and Meet, each with its own switch in Settings, under Agents. Sending chat messages, changing events, and sending or changing mail each sit behind one more switch. The single /mcp address is gone: turn a server on and point the agent at that server's address.
- Rewrite no longer returns a short draft with the instructions mixed into it.
- A document attachment opens as a PDF or as plain text only. Before, one that declared itself a web page opened as a page in the preview, scripts included.
- Attachments you open and pictures you paste are kept in a private folder, emptied when the app starts. Before, they went to the system's temporary folder, which other users of a Linux computer can read.
- Only Google's own servers can change the saved sign-in. Before, an answer from any host could add a cookie to it.

## 0.1.9 - 2026-11-17

- **12-hour or 24-hour times, as your system shows them.** Every time in the app follows the system's clock setting: messages, lists, Meet, Calendar, do-not-disturb hours, and the event editor.
- **The IRC list grouped by kind.** The list of the IRC layout keeps spaces, group chats, people, and apps together, each with its pinned conversations first. Group chats start with &, apps with +, and pinned rows with @. An unread conversation shows by its bold name in the accent color.
- **Status in the IRC list.** A person's row ends with their status mark: active, away, or do not disturb.
- Mentions and Starred open at once with what they showed last, then update from the network.

## 0.1.8 - 2026-11-16

- **Less work while you type.** The app redraws only what changed, so typing and moving the pointer over messages no longer rebuild the message list. It starts with less work, holds fewer decoded pictures in memory, and keeps its picture cache on disk to 512 MiB.
- The Meet call window opens on the display of the window you are using.

## 0.1.7 - 2026-11-16

- **Cards show more.** A card from an app shows its header image beside the title and subtitle, each label over its value, and bold text.

## 0.1.6 - 2026-11-16

- **Number keys for any view or conversation.** Cmd+1 to Cmd+9 (Ctrl on Linux and Windows) open what you assign: Home, Mentions, Starred, Calendar, Meet, or a conversation. Right-click a sidebar row, a view button, or a conversation and choose Assign shortcut; a key that is taken says what it replaces. Sidebar rows show their key. The defaults stay Home, Calendar, and Meet.
- A message that is only a Meet link reads "Shared a Meet link" in the sidebar and in notifications, not "Sent an attachment". A message that is only an app's card shows the card's title.
- On macOS, the menu bar's Settings, Color Theme, Find, View, and Go commands stay enabled when the call window is in front.

## 0.1.5 - 2026-11-15

- **The call's chat in the Meet window.** The call controls have a chat button with a count of messages from others. It opens a panel beside the video tiles that lists the call's messages and sends yours: Enter sends, Shift+Enter starts a new line, and Escape closes the panel. A new message shows beside the controls while the call window is in front, and as a notification otherwise.
- The sign-in lasts longer. The app saves the session as Google renews it during chat use, so a restart no longer goes back to the session of the day you signed in.

## 0.1.4 - 2026-11-15

- **IRC layout.** A narrow list of conversation names grouped by kind, a one-line title bar, and a list of members beside spaces.
- **IRC message style.** Time, sender, and text aligned in the monospaced font, without avatars or bubbles. The Density setting is now Message style.
- **Older spaces and group chats out of the way.** The Spaces and group chats setting keeps the ones not active in the period you choose behind a Show older row at the end of the list.
- **Threads in a pop-up.** A thread opens as a pop-up over the window. The Threads setting puts it back in the side panel.
- **Settings in more sections.** Appearance is split into Appearance, Layout, and Messages, and Settings sizes with the window.
- The filter chips wrap onto more lines instead of scrolling sideways.
- Meet calls open signed in when the call window still holds an older sign-in. Before, the call showed Google's sign-in page.

## 0.1.3 - 2026-11-15

- Settings shows the app's version.
- On Linux, an AppImage in a folder you cannot write to skips the update. Before, it downloaded the update every 4 hours.
- On Linux, the old AppImage is no longer left mounted after an update restarts the app.
- On Windows, an update no longer puts back a Desktop shortcut you deleted, and the downloaded installer is removed at the next launch.

## 0.1.2 - 2026-11-14

- A tab of the Rail keeps its label whole in a short window: the tabs keep a minimum height and the list scrolls.
- A menu widens to fit its labels. Before, a long checked item, such as Sort by most recent, was cut.

## 0.1.1 - 2026-11-14

- **Working in your apps menu on Linux.** The AppImage asks once whether to add itself to your apps menu, so the desktop shows Working's icon and not a generic one. A switch in Settings undoes it.

## 0.1.0 - 2026-11-14

- **Working runs on Linux and Windows.** Linux gets an AppImage for x64 and Arm64, with system notifications and color emoji; meetings open in your browser there. Windows gets an installer for x64 and Arm64, with system notifications. On both, one menu button in the top bar takes the place of the menu bar.
