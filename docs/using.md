# Using Lary

![Lary with a chat running and its changes in the side panel](assets/agent.png)

## The window

**Menu bar.** File / Edit / View / Help. On Windows Lary draws it with
the window's buttons (the window has no system frame); on Linux it sits
under your desktop's title bar; on macOS the menus are in the system menu
bar and the traffic lights sit over Lary's top bar.

**Sidebar.**

- New Agent, Automations and Customize at the top.
- Pinned chats, then every project with its chats nested under it (pinned
  projects first). Chats without a folder live in **Home**. Hover a chat to
  pin it; a project's **…** (or a right-click on it) has New chat, Pin
  project, Edit project and Open folder. Home's has New chat, Pin Home and
  Edit Home: it can be named, given a look, agents and where its new chats
  run like any project, and it stays where chats without a folder go.
- **Projects** are yours to make (the folder icon beside Projects, or New
  project in the composer's project menu). The dialog starts with the
  project's picture: click it to pick one of every bundled icon (over
  2,000, searchable), an emoji, or your own image (a transparent one shows
  the color behind it), and a color from the swatches or any color. Under
  it go the name, a main folder and more folders if you like (Claude Code
  and Codex can work in those too), the agents it works with (the first
  starts its new chats) and whether its new chats run in the folder or a
  new worktree. A folder your chats ran in shows as a project on its own;
  edit it to give it all of this.
- **A chat's** right-click menu has **Rename**, which turns its title in
  the list into a field (Enter or clicking away saves, Esc cancels), and
  **Edit…**, a dialog like a project's: its picture (icon, emoji or image,
  and a color), its name, Pinned and Archived, and Delete. **F2** renames
  the chat in focus in the list, or the open one.
- The filter menu groups by status, project or agent, sorts by activity,
  creation or name, and can show archived chats. Search opens from the
  magnifier icon.
- A status dot on every chat, pinned or not: running, needs input, ready
  for review, unread. Its agent's icon sits at the right, before the time;
  when a long title needs the room, the icon gives way first, fading from
  its left edge.
- **Rest on a chat** and a card opens beside the sidebar: its agent and
  project, how long ago (or that it's working, or waiting for you), its
  full title, where it runs, its model and its changes. Moving to the next
  chat shows its card at once.
- **Drag to reorder** projects (by their row), the side panel's tabs,
  browser tabs and queued messages: the item lifts and follows the pointer,
  the others slide aside where it would land, and letting go settles it
  there (Esc puts it back). A tab pulled well off its row becomes a chat or
  page dragged into the window.
- You at the bottom: one badge that opens Profile, Settings, Plan & Usage,
  Appearance, Harnesses, What's new and About. A dot on it means an agent
  has an update. New Agent, Automations and Customize stay at the top
  while the chats scroll.

**Tabs.** A chat's subagents open as tabs next to it.

- A single click opens a preview tab (italic) that the next click
  replaces. Double-click, Ctrl-click or middle-click keeps it.
- Ctrl+W closes a tab and Ctrl+Tab cycles through them. Right-click a tab to
  close others, keep it, rename or fork it.

**Side by side.** A chat's **⋯** menu splits the chat area into widgets:
**Split right** or **Split down**, up to four (quarters). A new widget
lists your recent chats to choose from. Each widget is a chat with its own
composer and its own **⋯** for the widget (split it, swap places, show its
chat alone, close it) and the chat (rename, fork, pin, archive, delete);
right-click its tab for the tab's menu.

- One widget is in focus; the others are greyed a little. Press one to
  focus it (its first press only focuses; scrolling works as it is), then
  type, answer or act in it. Typing anywhere goes to the chat in focus.
- Drag the lines between widgets to size them, and the line beside the
  side panel to size the panel (both kept). A widget's full screen button
  puts it over the others, and back (the others stay as they are).
- The side panel is one for all the widgets: its button stays at the
  window's right edge, and open or shut, it is so for every chat. It shows
  the chat in focus's details (or its empty state).
- Every chat on screen is marked open in the sidebar. Opening another chat
  from the sidebar puts it in the widget in focus; press an empty widget to
  focus it, and the next chat you open goes there.

**Drag and drop.** Drag a chat from the sidebar or a tab onto the chat
area:

- **Side by side:** work in both chats at once, each with its own composer.
- **Open in new tab** or **Open here**.
- **Add as context:** reference the dropped chat in your next message.

## A chat

- Prompts sit in sticky cards: pinned at the top while their turn scrolls
  by, a card folds up as the turn moves under it (its pictures go first,
  then its lines, down to three), never leaving a gap. Click one to edit
  it and send it again as a
  fork: the cursor is in it, after its text. Esc or clicking elsewhere
  closes the editor; with unsaved changes it asks whether to keep editing.
  An edit stays with its chat when you switch chats, close Lary or
  update it. Sending a new message closes an edit you didn't change; one
  you changed stays open.
- Reading, searching and thinking steps fold into "Explored …"; commands,
  edits (with inline diffs), plans and to-dos get their own cards. An
  edit's card shows its first lines; click it for all of them.
- **Light on memory, quiet at rest.** The window is drawn by a browser
  engine, set to keep its memory near what's in use: about half of what it
  would otherwise hold while long chats run. When another program has been
  in front for twenty seconds Lary gives back what it can (its window's
  engine goes to its low-memory level and Lary's own unused memory goes
  back to the system); chats keep running and the window keeps showing
  them, and the moment you're back everything is as it was. With nothing
  running the window does no work at all, and while things run, the
  lights passing over their labels, the spinners and a loading page's bar
  cost it next to nothing (they're moved for it, not redrawn by it).
- **Big chats stay quick.** Lary draws only what's in sight of a long edit
  or diff, keeps a subagent's own transcript (its screenshots, its long
  outputs) out of the chat's view (its tab shows it in full), and lets go
  of the memory of chats you aren't using (not on screen, in a tab,
  running, or among the last few you opened); they load again when opened.
  A turn that runs for a long time shows its newest steps (**Show earlier
  steps** above them brings back more), and turns scrolled out of sight
  cost nothing to keep on the page, so a chat is as quick an hour in as at
  its start.
  What a subagent did is a file of its own once it's done (in Lary's
  folder, `subs`, one compressed file per subagent), the chat keeping what
  its card shows and where the file is; its tab reads the file. A long
  chat's subagents are most of what it weighs, so chats stay small on disk
  and in memory, open quickly and save quickly. A chat saved before this
  loses its subagents' transcripts from its file the first time it's
  opened (they move, nothing is lost); **Export** puts them back in the
  one file. Ones no chat refers to any more go when chats are deleted for
  good.
  Pictures a chat holds (an agent's screenshots, images) are files of their
  own in Lary's folder (`media`, one file per picture), the chat keeping
  where they are; the window loads each from disk as it's shown. A chat
  saved before this loses its pictures from its file the first time it's
  opened (they move, nothing is lost); pictures no chat refers to any more
  go when chats are deleted for good.
- A turn's steps show as they come; when the agent finishes, with its
  answer after its last step, they slide shut under "Worked for 16s", with
  the answer (and any error) below and 👍 👎, copy, fork and the time.
  Click it to open the steps again. A turn you stopped (or that failed)
  stays open under "Worked for …", its steps and words in the order they
  came; one whose reply is done while work it started still runs shows
  "Working". "Worked for" counts to when the turn ended. Opening or
  folding one is remembered, and so are the cards you opened (commands,
  steps, explored files).
- A prompt timeline runs down the left edge: hover it to preview a prompt,
  click to jump there. It shows when there's room beside the text, and
  steps away when the text comes close.
- **Subagents and background work** are tracked live: pills in the row
  above the composer list what's running (with the queue and the changes
  beside them), and each subagent opens its own transcript in a tab:
  where you left it, else at its newest, following it while it works.
  Background Tasks shows each subagent's model, tools and context. Each
  running subagent and background command has its own stop button (Claude
  Code); Stop All stops the agent and everything it runs. Background work
  runs as long as it takes: Lary sets no limit of its own. Once the
  agent's reply is done and only its background work runs, the agent is
  free: the box sends (not stops), and a message goes straight in and
  shows in the chat at once, whatever Settings say for a busy agent.
  A subagent that finished and is given more to do (Claude Code's
  SendMessage, Codex's follow-ups) runs again in its own row and tab, and
  the message to it names it ("Messaged Echo test"): in a later turn or
  after Lary was restarted too, and whether or not the subagent ran in
  the background. The message is a step of the agent's, never listed
  among the terminals. Codex's and Cursor's
  subagents show their work the same way, under the call that started
  them; nothing a subagent says or uses goes into the chat's own reply or
  context.
- **Requests from the agent** (approve a command, answer a question, accept
  a plan) wait for you just above the input, once: not in the chat. An
  answered question stays in the chat as one line with what you picked.
  What you've picked or typed in one stays until you answer it: when its
  chat leaves a widget for a view of its own, when you come back to the
  chat, after a restart.
- **Links** in an agent's words open: a page in your browser, a file or
  folder (from the chat's folder) in the side panel's Files. Files and folders show an icon of their kind (braces for
  settings files, code, text, images, a folder), as do pull requests,
  issues and commits; other pages are plain links. A page's address written
  bare is a link too.
- **Add to chat:** select words in an agent's reply and a button over them
  adds them to your message as a quote. It stays while the chat goes on
  around it (another agent writing, the reply still coming) until you click
  or type elsewhere.

## The composer

- "+" for files and images, the agent and model picker, and send / stop.
  Typing while nothing you can type in has focus (no field, menu or
  dialog) types into the message box.
- A chat running in the agent's own app (a terminal, an IDE) shows the
  stop button as it would while running, but disabled: reply and stop it
  there, or here once it finishes.
- The model picker has a search box and one list of every enabled
  harness's models, your favorites first, each row just its name. While
  the list scrolls, a panel of icons beside it (★ Favorites, then each
  harness) shows which one you're in, and a click on one takes the list
  there; typing searches every model. On the picker's right, a card shows
  the model you point at (or the one in use): its context, what's left of
  the plan's windows, the accounts the chat can run as, and its options,
  with reasoning effort as a slider, context size, **Fast** and
  **Ultracode**, and **Favorite** (with its place among them once it's
  one). Changing an option on a model not in use switches to it.
  A chat runs as one account and keeps it: the one you pick for it or,
  if you pick none, the harness's default at its first message, which is
  the chat's own from then on. Making another account the default, or
  setting another chat to another account, never moves it. Pick another
  account in the card and the chat runs as that one from its next message;
  if its agent is working at that moment, the reply being written goes on
  as the account it started with (a running agent can't change its
  sign-in), the chat says so, and a message you send meanwhile waits in
  the queue and goes out as the new account once that reply is done.
  The card's other choices work the same way while an agent is at work:
  another model, effort, **Fast**, **Ultracode** or harness is the chat's
  from its next turn. The reply being written keeps what it started with
  (Lary says so once), and a message sent meanwhile waits and starts a new
  turn on your pick, rather than being answered by the old model. Pick
  back what the agent started with and messages go into it again. An
  agent that had finished its reply and only kept background work going
  is stopped for that new turn.
  Claude Code's models are listed by their real versions (Opus 5.5,
  Sonnet 5.5, …), and its **Default** row names the model the chat's
  account really gets. Codex's efforts end with **Ultra** where it offers
  it, and Pi's models take a thinking level.
  **Fast** (the same model, faster, at a higher price) is a switch on
  Claude Code's Fable 5.2, Opus 5.5 and Opus 5 and on Codex's models with a
  Fast tier, and **Ultracode** is a switch on Claude Code's models (not
  Haiku): big tasks run as workflows of many agents in the background, at
  whatever effort you picked, using much more of your plan. The picker
  shows it beside the model ("Opus 5.5 High · Ultracode"). The gear at
  the bottom of the rail opens the harnesses' models in Settings.
- `@` opens on what you can mention: **Files** (browse the project's
  folders, or add a whole folder), **Upload files** (from this computer),
  **Sessions** (another of Lary's chats, or a harness's own session on this
  computer), Claude Code's agents (to **Run as** or as **Subagents**) and
  the **Git diff**. Typing searches all of them at once.
- `/` lists what you can do: the modes, **Model** and **Reasoning**, a new
  chat, fork, the agent's own **Commands**, **Skills** and MCP prompts, and
  Lary's commands with their `/name` at the right. Typing searches them,
  models included.
- The menus are paths: the box says where the menu is. `/reasoning:` is the
  Reasoning page and `/model:op` searches the models for "op";
  `@sessions:` (or `@chats:`) is Sessions and `@files:src/ui/` that folder
  of the project. Type a path to go there; pick a page and its path is
  written; ← or Backspace with nothing searched takes a step back.
- The "+" beside the box attaches files and images, opens those pages
  (a file, a session, a subagent, the diff, the agent's commands and
  skills, each with its path at the right) and turns plan mode on, forks
  the chat or opens its MCP servers.
- `@` and `/` work wherever the cursor is, on any line of the message.
- Paste or drop images and files. Pasted text goes in the box up to 900
  lines (or 100,000 characters); more than that is attached as a file, and
  Ctrl+Shift+V pastes it as text anyway.
- Messages sent while the agent works steer the running turn or wait in a
  queue (Settings → Agents; Ctrl+Enter does the other). A queued message can be sent at once or taken back.
  The box goes back to one line once a message is sent. Typing fast,
  anywhere in the text, keeps the cursor where you type.
- **Spelling** is checked with Hunspell, the engine Chrome's spelling is
  built on, and its English dictionary. Right-click a misspelled word for
  its corrections (it's selected for you), or Add to Dictionary.
- The sliders button beside **+** holds the chat's settings: its mode and
  permissions (each a submenu), the agent's MCP servers and skills, and
  for a chat that has started, Pin, Fork, the agent's own CLI and Export as.
  **+** attaches files and mentions.
- Below it: the branch, where the chat runs (this PC, in a worktree or the
  checkout itself), and two rings for plan usage and
  context; click them for the breakdown. The plan ring is the plan of the
  account this chat runs as, named at the top of its panel; what an agent
  reports of its limits counts for the account it was started as. Two
  accounts whose limits reset at the very same second are one Claude
  account saved under two names (a setup token made while the browser was
  signed in to the other account: the token can't be asked whose it is);
  their panels and Plan & Usage say so, and how to fix it. What a
  Claude Code chat's context is made of is counted when you open the
  context ring (Claude Code counts it, which doesn't use your plan) and
  kept with the chat. The panel always says what the ring says: while the
  agent writes, what came since the last count shows as a part of its own
  ("Since it was counted"), and it's counted again when the agent pauses
  or the panel is opened after the reply.

## The side panel

"On ‹project›" lists **Changes · Browser · Terminal · Files**. The panel is
one for every chat: open or shut, with the same tabs, it shows the chat on
screen (in focus, side by side), and its empty state where that chat has
nothing to show. Nothing opens it but you, or an agent using the browser in
the chat on screen.
Beside the chat it's never narrower than its tools need (wider on a wide
window: the chat gives way first), and its tabs scroll sideways when they
don't fit, with the mouse wheel too. The button at its top right shows it
**full screen**, over the whole chat area with its tabs on top, and out
again (it's remembered).

**A chat's own tabs.** Every chat (alone or in a widget) has one row of
tabs: its own and its subagents', then the tools opened in it. Its **+**
opens Files, Terminal, Browser, Changes or Background Tasks in the chat
itself, or a file or page by its name or address; the tool shows in the
chat's place under its header, and the chat's tab shows the chat again
(as it was). Drag them into another order; × or the middle button closes
one; they stay with the chat. A tool shows in one place at a time: where
the chat shows it, the side panel says so and can take it back ("Show it
here"); a chat's browser pages show while it's in focus.

- **Changes:** Local Changes (git) or Agent Edits, picked from the menu at
  its top (each with its file count), file by file (a few small ones open
  by themselves; a long diff shows its first 300 lines, the rest on
  **Show more**), with discard, commit,
  commit & push and Create PR (through `gh`). The branch sits at the
  right of the header. It keeps up by itself: files changed, staged or
  switched show within two seconds, with nothing to refresh. A worktree's
  branch can be merged back from here.
- **Browser:** a real browser in the panel. On Windows its pages run on
  Chromium, the open-source engine Chrome is built on, which Lary runs
  itself (as Electron apps do): Lary is the browser, not a Chrome
  window. Its first use downloads the engine once (about 186 MB, see
  [install.md](install.md#the-browser-engine)). It has its own profile,
  so sign in to sites there separately from your Chrome. On macOS and
  Linux it uses the system's web view. Agents drive it through Lary's
  browser tools, in the same tabs you use. An agent can lock a tab while
  it works there: while its chat runs, your clicks and keys don't reach
  that page, and you watch. Point at the page and it greys a little, with
  a round button in the middle that unlocks it, so you can use it too (the
  agent is told, and can lock it again). Menus and tooltips open over a
  page at once, with the page live around them. A browser tool call that
  gets no answer from the page (frozen or busy) fails within two minutes
  and says so, rather than holding the agent up. Annotate mode lets you point at
  elements and send them to the agent. Drag a page into a chat as context.
  A page that can't be reached gets Lary's own message with Try again,
  pop-ups and new windows open as tabs. Developer tools (F12 or
  Ctrl+Shift+I in the page, or Inspect in its right-click menu) opens
  Chromium's DevTools. Where they dock is picked in DevTools' own menu, as
  in Chrome (⋮ → Dock side: right, left, bottom, or a window of its own);
  drag the line between page and DevTools to size it; both are
  remembered. A tab's right-click
  menu offers New Tab to the Right, Reload, Duplicate, Copy Address, Open
  in Your Browser, Add to Chat, Developer Tools and the Close actions; the
  middle button closes a tab. A new tab puts the cursor in the address
  bar, and a page loading never takes the keyboard from where you type.
  A tab nobody has looked at or used for 15 minutes goes to sleep (on
  Windows): its page closes, which gives its memory back (an ordinary
  site holds 10 to 150 MB), and the tab stays in its row, quieter, with a
  moon for its globe. Its page loads again, scrolled to where it was, when
  you open the tab or an agent's tools use it (the agent is told it was
  loaded again). A tab stays awake while it's the one on screen, loading,
  locked for its agent, has its DevTools open, plays sound, or has
  something typed into it. Tabs come back the same way when Lary starts:
  the one you were on loads, the others wait asleep until wanted.
  Settings → Agents → Sleeping Tabs turns it off.
- **Terminal:** real terminals (your shell: PowerShell on Windows, `$SHELL`
  on macOS and Linux), plus read-only views of
  the agent's own background commands.
- **Files:** tabs, quick open, a file tree and a code editor: Monaco (VS
  Code's editor) in Lary's colors, with the code theme you picked in
  Appearance and the Text Size. It edits any text file; Ctrl+S saves, a
  dot marks a tab with unsaved changes, and a change made on disk (an
  agent's edit) comes in when you haven't changed the file yourself. JSON,
  CSS and HTML are checked and completed as you type; other languages are
  colored. Wrap and the minimap are buttons in the path bar.

## New Agent

![New Agent](assets/new-agent.png)

A centered composer with the project and environment pickers. The project
menu searches your projects and also has Home (no project folder), New
project and Manage projects. The environment menu runs the chat on this PC
(your own cloud is coming) and, in a git project, in a new worktree, in a
worktree that's already there (searchable; those a chat runs in come
first, with each one's branch and commit), or in the checkout itself. On
the far right is the branch it starts on: for a new worktree, the branch
the worktree starts from; for the checkout itself, picking one switches to
it. **Plan New
Idea** (Shift+Tab cycles modes) starts in planning, and **Multitask** runs
one prompt on several agents in parallel. A message left here waits as a
draft.

## Automations

![Automations](assets/automations.png)

Scheduled, interval and on-commit agent runs, with templates to start from.
They run on your computer with the agents you have installed.

## Customize

Every MCP server, skill, subagent, rule, command, hook and plugin across
Claude Code, Codex, Cursor, OpenCode, Gemini CLI, Hermes and Droid, read from
each agent's own configuration and tagged with the agents that use it.

## Settings

- **Profile:** your name, photo and a year of your AI work.
- **General:** startup (tips, window restore),
  notifications, completion sound and the tray icon.
- **Agents:** how agents run: the default agent, autonomy, starting new
  ones in a worktree, sending (Ctrl+Enter, and steer or queue while one
  works), the browser for agents, sleeping tabs, continuing interrupted
  agents, folding a finished turn's steps and showing reasoning.
- **Appearance:** themes, accent and per-token colors for light and dark,
  fonts (the interface is set in Inter, built into Lary), **Text Size** (Small to Larger: every kind of text and its spacing
  move together), zoom, density, **Button Corners** (Balanced is a
  moderate scale; Solid squares it off, Rounded brings back pills and
  circles), sidebar side and **Reduce Motion** (motion is already short;
  this turns it off).
  **Home Background** puts an image or GIF behind the new chat screen (never
  in a chat), fading into the page: an effect (Dither, Grain or Vignette),
  brightness, blur, opacity, how it fades, an overlay in the page's color and
  **Composer Blur** (a frosted, see-through composer over the picture). **Save current** keeps it under
  **Wallpapers** on this computer; click one to switch to it.
- **Plan & Usage:** plan limits with reset times; tokens, cost, sessions
  and cache hits against the previous period; breakdowns by agent, model
  and project; an activity heatmap.
- **Harnesses:** Lary Chat and every agent found on this computer
  (the rest wait under Not installed). Each has a page in tabs: its
  **Accounts** (sign-ins, API keys and endpoints, checked when you ask),
  **Models** and defaults, **Connection** (how Lary connects to it, with
  the command each way uses) and **Version**, with updates and turning it
  on or off at the top.
- **Source Control**, **Sessions** (Normal or Companion mode, importing a
  session, harness sessions in @), **Workspaces**,
  **Shortcuts** and **About** (version, update channel, release notes,
  and **Storage**: how much Lary takes on this computer, opening to a bar
  and a list of what for (chats, deleted chats, attachments, pictures in
  chats, subagents' work, the browser's
  engine and data, the window's cache, agent accounts and runtimes,
  pictures, caches, updates, settings), each with its share and, under the
  pointer, its exact size).

## Lary reopens as you left it

While Lary starts, its loading screen shows the Lary mark and what it's
doing ("Opening “…”"). It opens the chat you left again, loaded in the
background; any other page (Settings, Customize, …) opens Home instead. A
chat that can't be opened, or that Lary closed while opening last time,
isn't opened again: Lary starts on Home, says which and why, and marks the
chat in the sidebar.

Opening a chat later works the same way: the chat area greys while it
loads (the rest of the window keeps working, and another chat can be
picked meanwhile); one that can't be opened leaves you where you were,
with the reason and a mark on its row.

Whether Lary was closed, updated or stopped, it comes back on the same
chat, with each chat's tabs, the side panel, each chat's browser pages,
terminals with their recent output, open files and the commit message
being typed, scroll position, queued and half-typed messages, the
sidebar's state, the chats side by side, the
cards and groups left open or folded, and the searches and filters of
every page. A chat is written to disk as soon as its agent rests, and
every running chat once more as Lary closes, so an agent's last words
are there when it reopens (with "Interrupted when Lary closed" after
them if it was still running).

## Keyboard

| Action | Windows / Linux | macOS |
|---|---|---|
| New agent | Ctrl N | ⌘N |
| Command palette | Ctrl K / Ctrl Shift P | ⌘K / ⌘⇧P |
| Toggle sidebar | Ctrl B | ⌘B |
| Toggle side panel | Ctrl Shift J | ⌘⇧J |
| Terminal / Changes / Files / Browser | Ctrl J / Ctrl E / Ctrl G / Ctrl Shift B | ⌘J / ⌘E / ⌘G / ⌘⇧B |
| Close tab / next tab | Ctrl W / Ctrl Tab | ⌘W / ⌃Tab |
| Zoom in / out / reset | Ctrl = / Ctrl − / Ctrl 0 | ⌘= / ⌘− / ⌘0 |
| Focus composer | Ctrl L | ⌘L |
| Stop agent | Ctrl . | ⌘. |
| Settings | Ctrl , | ⌘, |
| Import a session (all of them, in Companion mode) | Ctrl Shift I | ⌘⇧I |

Lary shows each shortcut the way your system writes it. In the
terminal, copy and paste are Ctrl+Shift+C / Ctrl+Shift+V on Windows and
Linux (Ctrl+C / Ctrl+V with a selection) and ⌘C / ⌘V on macOS.
