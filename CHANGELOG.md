# Changelog

Every Lary release and what changed in it. Versions follow
[Semantic Versioning](https://semver.org): the major number for breaking
changes, the minor for new features, the patch for fixes. Previews carry a
suffix such as `-beta.2`.

## 0.1.61 — 2026-12-10

### Fixed

- A model picked while the chat's agent works is the chat's from its next turn, and Lary says so: the reply being written keeps the model it started with, and a message sent meanwhile waits and starts a new turn on your pick instead of being answered by the old model (the same for effort, Fast, Ultracode and another harness; pick back what the agent started with and messages go into it again)
- Two accounts that are really one Claude account are told apart from two real ones: when their limits reset at the very same second and are as full as each other, their plan panels and Plan & Usage say they're the same account saved under two names, and how to fix it (a setup token made while the browser was signed in to another account uses up that account's plan under the name it was saved with; the token can't be asked whose it is)
## 0.1.60 — 2026-12-10

### New

- Browser tabs nobody has looked at or used for 15 minutes go to sleep: the page closes and gives its memory back (an ordinary site holds 10 to 150 MB), the tab stays in its row with a moon, and its page loads again, scrolled to where it was, when you open it or an agent uses it (the agent is told); the tab on screen and tabs that are loading, locked for an agent, with DevTools open, playing sound or with something typed in them stay awake; when Lary starts, only the tab you were on loads and the others wait asleep; Settings → Agents → Sleeping Tabs turns it off (Windows)

### Fixed

- A chat runs as its own account and keeps it: the one picked for it or, with none picked, the default at its first message, which is the chat's own from then on (another account made the default, or another chat set to another account, no longer moves it); set to another account while its agent works, it says that the reply being written goes on as the account it started with, and a message sent meanwhile waits and goes out as the new account once that reply is done, never into the agent still running as the old one (it was, so a chat showing one account went on using up another); the plan ring and its panel are the plan of the chat's own account, named in the panel, and what a running agent reports of its limits counts for the account it started as, not the one the chat was set to since; an account at its limit shows its real numbers when asked
- The context ring and its panel always say the same: the panel's total is the ring's, what came since Claude Code last counted the context shows as a part of its own until it's counted again, and it's counted again whenever the panel is open and the agent pauses, and when it's opened after a reply (it was counted once per message, so a reply that grew the context without a new message left the panel on an old count that disagreed with the ring)
- A subagent that Claude Code sends a message to (SendMessage) runs again in its own row and tab in every case: in a later turn or after Lary was restarted, and when the subagent hadn't run in the background; the message is a step of the agent's and no longer shows as a terminal named SendMessage (chats recorded that way show right too)
## 0.1.59 — 2026-12-09

### Faster

- Lary's window holds less than half the memory and does no work at rest: its engine keeps its memory near what's in use (two long chats streaming side by side: 575 MB down to about 230 MB, at rest 545 MB down to under 200 MB) and gives back what it can once another program has been in front for 20 seconds (chats keep running, the window keeps showing them); the light passing over working labels and a loading page's bar no longer make the window redraw at every refresh of the screen (one lit label cost a sixth of a processor with nothing else going on), an open browser page no longer keeps it busy (42% of a processor, at rest), and your photo and projects' pictures are held at the size they're shown

### Fixed

- Long chats with subagents stay quick and light however long they run: a turn shows its newest steps (the earlier ones on Show earlier steps) and turns out of sight cost the window nothing, so it no longer slows as a turn grows; a finished subagent's work is a file of its own in Lary's folder (its tab reads it, Export puts it back, Storage lists it), so a chat with many subagents is a fraction of its size on disk and in memory and opens several times faster; saving no longer copies the chat or stalls the window (a save of a big chat took over a second every three seconds, now a few hundredths, and the bigger the chat the less often it's saved); with two such chats running side by side Lary's own memory stays in the hundreds of MB (it passed 2 GB) and the window no longer freezes; the working indicators cost the window a fraction of what they did
- The browser's tabs keep a readable width when there are many and the row scrolls (the wheel too), with the tab you choose brought into view (they were squeezed until they couldn't be told apart or reached)
- The row under the message box stays on one line in a narrow widget: the branch's name shortens first, then the words beside the numbers go, then the labels, leaving the icons and rings (their tooltips say the rest); "This PC" no longer wraps onto two lines
## 0.1.58 — 2026-11-30

### New

- Pictures a chat holds (an agent's screenshots, images) are files of their own in Lary's folder, the chat keeping where they are: chats stay small on disk and in memory (one of 226 MB is now 3.7 MB and opens in a quarter of a second), the window loads each picture from disk as it's shown, a chat saved before loses its pictures from its file the first time it's opened (they move, nothing is lost), pictures no chat refers to go when chats are deleted for good, and Storage lists them

### Fixed

- Split into widgets, closing the side panel gives the widgets the whole width again (its space stayed empty); the custom color swatches and a Settings row no longer keep a look they had before
## 0.1.57 — 2026-11-30

### Fixed

- Split into widgets, the side panel can be sized again: drag the line beside it (kept)
- Big chats stay quick and light: switching between widgets no longer draws both chats again (from about 3 s to a few ms), a chat opened into a widget starts fresh, a closed edit card draws only the lines in sight, long diffs show their first 300 lines (the rest on Show more) and only small ones open by themselves, a subagent's screenshots and long outputs stay out of the chat's view (its tab shows them), and chats not in use give their memory back
## 0.1.56 — 2026-11-30

### New

- Claude Code's task list (its TaskCreate and TaskUpdate tools) shows as the chat's to-dos, carried on from earlier turns
- Pasted text stays in the box up to 900 lines (or 100,000 characters); only more than that becomes an attachment
- The @ and / menus are paths: /reasoning: opens Reasoning, /model:op searches the models, @files:src/ui/ that folder, and picking a page writes its path; @ has one Sessions page (Lary's chats and the harnesses' own, @chats: too) and Upload files; the + menu lists a file, a session, a subagent, the diff, the agent's commands and skills, plan mode, fork and MCP servers
- The chat area splits into widgets: up to four chats side by side, stacked or in quarters, each with its own composer, a ⋯ menu for the widget (split right or down, swap, show alone, close) and the chat, and its tab's right-click menu; the one in focus as it is, the others greyed a little until pressed; the lines between them drag to size them; the side panel stays open on the chat in focus; every chat on screen is marked in the sidebar
- The side panel shows a chat's changes, its diffs (open or folded as left), its files and file list at once when it shows that chat again, as last read while they're read afresh; a file opened from outside the chat's folder shows from its own folder
- Links in an agent's words open: pages in your browser (an address written bare is a link too), files and folders in the side panel's Files, each file or folder with an icon of its kind (braces for settings files, code, text, images, a folder), as are pull requests, issues and commits
- Settings → About → Storage: how much Lary takes on this computer, opening to a bar and a list of what for (chats, deleted chats, attachments, the browser's engine and data, the window's cache, agent accounts and runtimes, pictures, caches, updates, settings), each with its share and its exact size under the pointer
- Every chat in the sidebar has the same status dot, pinned or not, its agent's icon at the right before the time (giving way first to a long title, fading from its left edge); resting on a chat opens a card beside the sidebar in place of the tooltip: its agent and project, how long ago (or working, or waiting for you), its full title, where it runs, its model and its changes, row to row at once
- Dragging to reorder projects, the side panel's tabs, browser tabs and queued messages: the item lifts and follows the pointer both ways, drawn over everything (no list edge cuts it or its shadow), the others slide aside where it would land and the drop settles it there (Esc puts it back); a tab pulled well off its row becomes a chat or page dragged into the window
- Every chat has one row of tabs of its own, alone or in a widget: its tab and its subagents', then the tools opened in it from its + (Files, Terminal, Browser, Changes, Background Tasks, or a file or page by its name), shown in the chat's place, dragged into any order and kept with the chat (a tool shows in one place at a time: the side panel offers to take it back); the side panel's merge button is now full screen, over the whole chat area and out again, and a widget goes full screen over the others the same way

### Fixed

- An edit being written keeps one height once it's past three lines: a window on its newest lines, the latest at the foot and the older ones fading out at the top (the card grew and shrank as lines came in)
- A pinned chat shows only under Pinned in the sidebar, not in its project's list as well; it stays that project's chat
- A chat in the Home project names it in the header (Home, or what you renamed it to), as other chats name their project
- The model picker opens in one piece (its card no longer shows alone a moment before the list, and its dots are drawn before it opens), and the reasoning bar's dots are a crisp grid in rows at the same heights at any screen scale, travelling with the knob, lighter at a lower level, a new level still stirring those along its way
- A project whose chats are all pinned stays listed in the sidebar
- The side panel is one for every chat: open or shut for all, with the same tabs, its button at the window's right edge, showing the chat in focus (an empty widget in focus: its empty state); pressing an empty widget focuses it, and a chat opened from the sidebar goes into it; only the window's top bar moves the window, no chat's header
- What's picked or typed in an agent's question (and a request's note) stays until it's answered: when its chat leaves a widget for a view of its own, when you come back to the chat, after a restart
- The button over words selected in an agent's reply is Add to chat, solid under the pointer, and stays while the chats go on around it (another agent writing, the reply still coming, a scroll elsewhere) until you click or type elsewhere
- Lary stays quick with chats writing side by side: a chat's scrolling stays in the window (the app hears of it once it settles), the working spinner turns and the shimmer steps without repainting the window every frame, a reply being written is followed a line at a time, tab rows are measured only when they change, and nothing draws frames while idle (with two chats writing, the window does about half the work it did)
## 0.1.55 — 2026-11-30

### New

- The model picker shows a card beside it for the model you point at (or the one in use): its context, output, price and plan windows, the accounts it can run as, reasoning as a slider and its other options; favorites come first, and a rail of the harnesses follows the list as it scrolls
- A browser tab is locked or unlocked, nothing else: an agent's tools lock and unlock it, and pointing at a locked page greys it a little with a round button that unlocks it; menus, tooltips and cards open over a page at once with the page live around them, tabs switch with no blink, and a page typed into a new tab shows at once

### Look and feel

- Merged with the chat, its tabs and the panel's are one row that scrolls as a whole: the project's name and each tab stay whole, and an edge with more tabs past it fades
- The chats sidebar, the side panel and the rail no longer animate when drawn again (switching chats, back from Settings, opened or folded), and what's chosen in them changes at once
- The model picker is one list of names, its harnesses in a panel of their own that shows beside it while the list scrolls, and its card opens on the right; reasoning is a bar in Lary's ink with living dither dots that settles on a soft spring
- The model picker is smaller, the reasoning bar is still until a level is picked (then only the dots along the knob's way shift and settle), its knob sits in an even ring with the dots evenly inside the bar, and the card's account choice is a segmented row
- The model card picks the account from a small searchable list under a plain name button, and the plan windows' percents keep one width so their bars line up

### Fixed

- A round that went on after a rest shows its time even when it took under a second
- In a narrower window the chat takes the whole width (an empty strip stayed where the side rail was), and widening the window brings the sidebar back as it was
- A Claude Code subagent given more to do after it finished runs again in its row and tab (it stayed "completed"), and the message to it names it; Codex's and Cursor's subagents show their work under the call that started them instead of in the chat, and Cursor's failures show as errors, not as its reply
## 0.1.54 — 2026-11-20

### New

- A chat waiting for your answer shows an amber mark, and notifications skip the chat you're looking at and come as one for requests together

### Look and feel

- A long prompt pinned over its reply folds to whole lines as a whole box: its outline intact, its last line fading a little, a light shadow while it floats

### Fixed

- Stopping a background command ends what it started (an emulator, a server), and a chat whose last command you stopped no longer stays working
- A turn that rests on background work and goes on folds each round under its own "Worked for", with its answer below; resting with its answer given, it folds under "Working"
- The model menu stays open when you turn Fast or Ultracode on or off
- A setup-token account's plan limits are asked for when you open a plan panel or refresh it, and a chat's context breakdown loads while it waits on background work
- A subagent's tab is named by its task and stops spinning once it's done, its summary is its answer, and Background Tasks shows while a subagent's tab is open
## 0.1.53 — 2026-11-18

### Look and feel

- Nothing peeks out around the pinned prompt card as the chat scrolls under it

### Fixed

- A Claude Code chat continues where its session was last written, so "No conversation found" no longer stops it after an import, an account switch or a new default account; one that's nowhere goes along as context
- The chat follows the thinking as it's written, and stops following the moment you scroll up (until you're back at the bottom or send)
## 0.1.52 — 2026-11-18

### Look and feel

- The browser's selected page tab stands out and joins its bar

### Fixed

- A chat run as one of your Claude Code agents gets its prompt, tools and MCP servers: your agents, skills and commands come along to Lary's account folders
- Claude Code's thinking shows (as its summary)
- Renaming a pinned chat in place no longer closes at once
- The home box starts clear after a new chat (no @ agent to run as or / mode left)
- An update counts by the version it leaves; when Droid's own updater refuses, its installer runs instead
## 0.1.51 — 2026-11-18

### New

- The side panel merges with the chat into one row of tabs; its tabs scroll with the wheel, its browser bar fits when narrow, and it keeps a minimum width
- DevTools dock where you pick in their own menu (right, left, bottom or a window), as in Chrome

### Fixed

- A Claude Code account on a setup token shows its plan's limits (5-hour, week and Fable's week), not "API key"
- Model lists refresh wherever they're shown (the picker, the / menu, automations), and lists an older Lary read are read again
- Lary's browser tools never hang: a call the page doesn't answer fails within two minutes, and a call you stop shows as stopped
- Codex runs its tools on Windows: Lary downloads its whole package, with the command runner it needs
- A stopped or waiting turn stays open with its steps in order; only a finished one folds under "Worked for", which counts to the turn's end
## 0.1.50 — 2026-11-18

### New

- Claude Code's models show by version (Opus 5.5) first, its aliases and older models under All
- Ultracode is a switch beside Fast that works at any effort, not an effort level
- Chats get an Edit dialog with icon and colour, Rename in place in the list, and F2 to rename
## 0.1.49 — 2026-11-18

### New

- Rename any account and change a setup token or key from its menu, which shows a line only between groups
- Archived and Deleted chats in Settings, deleted ones kept 10 days to restore, archived ones kept unless set to go
- Lary starts on a loading screen, opens chats in the background, and never reopens one it can't open

### Look and feel

- Cursor shows as its own glass cube

### Fixed

- Reopening a chat whose browser was open no longer closes Lary, and a new install gets its browser engine again
- Default says what really runs for the chat's account, the model lists stay current, and a reply that ran another model says so
## 0.1.48 — 2026-11-18

### New

- A Claude setup token account shows the command to copy or run, with shorter explanations
- Lary keeps its own sessions, imports one from File → Import Session or sends one as context with @, and Companion mode still syncs every harness's

### Fixed

- Claude Code, Codex, Cursor and Grok connect only their official way, and the tab that shows it is called Connection
- Harness logos show in full colour in the sidebar, menus and settings, not greyed out
## 0.1.47 — 2026-11-18

### New

- Larrier is now Lary, and an installed Larrier moves over on its own
- Claude Code, Codex, Cursor and Grok run the official way, on Lary's own copies, apart from your own setup

### Fixed

- Larrier's chats and settings wait for Larrier to close before moving to Lary, so none are left behind
## 0.1.46 — 2026-11-16

### New

- An Agents page for how agents run, and an option to keep finished steps open
- @ and / menus you can browse and search, working anywhere in the message
- An OLED theme, a white chat on soft gray with an ink accent
- A picture behind the new chat screen, with effects and saved wallpapers
- Ultracode and Fast for Claude Code, Fast for Codex, thinking levels for Pi

### Look and feel

- Steps get room to breathe, on one even rhythm

### Fixed

- "Planning next moves" shows where the reply will appear, so it no longer jumps
- The branch menu opens on its branches at once, with no loader
- Right-click menus hold the window until they close
- A lone chat tab keeps room at its end
## 0.1.45 — 2026-11-15

### New

- Projects you make, with a look, folders and agents
- A new project dialog with a big picture, every icon, emoji, your own image and any color
- Pin and edit Home like any other project
- One menu for Local Changes or Agent Edits, the branch in the header, and live updates
- A finished turn's Worked steps fold away smoothly

### Look and feel

- Short counts and one edge in the plan and context panels
- The top stays put, and one badge for you and settings
- Your profile's menu opens centered over its badge
- Menus fade in and out, quickly, instead of sliding
- A roomier model picker
- New icons for Commit and Commit & Push

### Fixed

- A placeholder that doesn't fit gets the two-line box
- The taskbar keeps Lary's icon while it's busy
- Very large chats from other apps no longer keep Lary busy
- A menu in a row no longer clicks the row
- Typing, the right-click menu and Find work in the file editor
- A preview tab's italic title is no longer cut off
- A changed line's color reaches its end when scrolled sideways
- A menu that opens upward keeps its bottom padding
## 0.1.44 — 2026-11-15

### New

- One place for every harness and the accounts it runs as
- Grok Build, xAI's coding agent
- A page per harness in tabs, and how each one runs
- A compact model picker with favorites
- Submenus open beside their menu
- Cleaner project and environment menus
- Chat settings, a branch picker and worktrees by use

### Look and feel

- Quick, plain motion that never stretches the layout
- One moderate corner scale instead of pills and circles
- Small, quick labels in the theme's own colors
- One type scale for the whole interface
- One spacing scale and one control height
- Fast and smooth instead of instant
- Claude Code shows Claude's own mark
- A cleaner automation dialog
- Inter built in, one size up
- Plain + and settings buttons

### Fixed

- Menus no longer block the window
- Ask Claude Code what a context holds only when it's opened
- Dropdowns open below, one submenu at a time
## 0.1.43 — 2026-11-04

### New

- The agent's own tabs, and steadier browser tools

### Fixed

- Take a message in when Claude asks with it; no time limit
- Send straight in while only background work runs
- Keep the caret where you type, typing fast anywhere
- Keep an agent's last words when Lary closes
## 0.1.42 — 2026-11-04

### New

- DevTools beside the page, a tab menu, pages that wait
- Stop one background task; send while only subagents work
- A code editor in the Files panel (Monaco)

### Fixed

- No Working heading, a prompt that folds, state kept per view
## 0.1.41 — 2026-11-04

### New

- Run pages on Chromium's engine inside Lary
- Keep a prompt's edit with its chat, focused, closed when untouched
- Typing with nothing focused goes to the message box
- Show a chat running in another app as running, disabled

### Fixed

- Build on macOS and Linux again
## 0.1.40 — 2026-11-03

### New

- Own error pages, pop-ups as tabs and DevTools in a tab
- Chrome's spelling engine, with corrections on right-click
- One row for running work, the queue and changes
- Show subagents' model, tools and context in Background Tasks
- Keep each chat's context breakdown up to date

### Fixed

- Show the toolbar's tips above the page
- Keep typing in a page when Lary comes back to the front
- Go back to one line after sending
- Keep a turn as it is when it ends, errors where they came
- Shorter pinned prompts, a themed Quote button, text cursor on text
## 0.1.39 — 2026-11-03

### Fixed

- Show a question the agent is waiting on once
- Ask questions, approvals and plans above the input only
## 0.1.38 — 2026-11-02

### New

- One text size for all of Lary's text

### Fixed

- Open menus, dialogs and tooltips without resizing them
- Leave the side panel as it is when opening a new chat
- Open an agent's browser as a regular tab
## 0.1.37 — 2026-11-01

### Fixed

- Check and download updates without a GitHub token
## 0.1.36 — 2026-11-01

### Fixed

- Show Lary's icon in Linux notifications
## 0.1.35 — 2026-11-01

### New

- Run on macOS and Linux
- Install and update on macOS and Linux

### Fixed

- Keep API keys on Linux after logging out
## 0.1.34 — 2026-11-01

### Fixed

- Give narration back to chats Lary ran before 0.1.33
## 0.1.33 — 2026-11-01

### Fixed

- Show narration as reply text instead of thinking
## 0.1.32 — 2026-11-01

### New

- Look up each agent's latest version and update command
- Install, update and flag outdated agents in Agents

## 0.1.31 — 2026-11-01

### New

- Restore chats, panels and terminals after a restart
- Persist page searches, filters and unfinished forms

### Fixed

- Allow sending a queued follow-up while agent is stopped

## 0.1.30 — 2026-11-01

### New

- Choose a model's context size in its Edit menu

### Look and feel

- Mark the active agent in the model picker with a check

## 0.1.29 — 2026-11-01

### Fixed

- Clear the New Agent draft when sending
- Make Back return to the view Settings was opened from
- Open website in the browser and rename Usage section

## 0.1.28 — 2026-11-01

### New

- Choose the account a chat runs as in the model picker

### Fixed

- Share one account list between Accounts and Agents

## 0.1.27 — 2026-11-01

### Fixed

- Show sign-in state and email for each account
- Run /login and /logout in a terminal
- Skip Claude Code local commands when importing sessions
- Fill the avatar with the profile photo everywhere

## 0.1.26 — 2026-11-01

### Fixed

- Keep the current login as default when adding another

## 0.1.25 — 2026-11-01

### New

- Add a Profile settings tab with usage statistics

## 0.1.24 — 2026-11-01

### New

- Add an existing agent folder as an account
- Show models first and add Edit and Reset to the picker
- Always show the agent mode beside the environment
- Animate search expanding from its icon

### Fixed

- Avoid transient menu scrollbars and clarify environment menu
- Mark the prompt being read in the prompt timeline

## 0.1.23 — 2026-11-01

### Fixed

- Refresh plan limits periodically

## 0.1.22 — 2026-10-31

### New

- Keep drafts, side panel and browser state per chat
- List unsent New Agent messages as drafts
- Insert selected agent text as quote objects
- Add Ctrl+Shift+V to paste long text as plain text
- Show added and removed line counts on tool calls

### Fixed

- Check for new releases every ten minutes

## 0.1.21 — 2026-10-31

### Fixed

- Don't treat background tasks as an active turn

## 0.1.20 — 2026-10-31

### Fixed

- Check for updates periodically and install on exit
- Render the context bar as one connected line

## 0.1.19 — 2026-10-31

### Fixed

- Refresh tab titles for tabs opened from a link

## 0.1.18 — 2026-10-31

### New

- Run the Browser tab on Google Chrome when installed
- Open new tabs on the New Tab page
- Drag a browser page into a chat as context
- Read Claude Code's context usage breakdown
- Show plan usage and context as two rings under the box

## 0.1.17 — 2026-10-31

### Fixed

- Restore the composer height and style its text copy at once
- Center the drawn cursor in one-line fields
- Stop the prompt card sliding when editing it
- Place the page on its panel at any zoom level

## 0.1.16 — 2026-10-31

### New

- Host real WebView2 pages and add the agent browser tools
- Add annotate mode to point at page elements for the agent

## 0.1.15 — 2026-10-31

### New

- Allow taking back a message sent into a running turn

### Fixed

- Use only Lary's own loaders and drop the dots loader

## 0.1.14 — 2026-10-31

### New

- Unify loaders into one library by purpose
- Show mentions and commands as objects inside the text
- Offer spelling suggestions in the context menu
- Hide chats of a harness that is turned off

### Fixed

- Draw a thin text cursor placed correctly in RTL and mixed text
- Keep a sent message in place when editing it
- Wrap long file names and scroll wide diffs in the Changes tab
- Keep the side panel's + menu on screen

## 0.1.13 — 2026-10-30

### New

- Copy, save and open images from the context menu

### Fixed

- Stop dropping a message sent after a background command
- Show the chat's agent in the session rail, not the composer
- Hide the drawn text cursor when a dialog or menu covers it
- Stack right-click menus above dialogs and the image viewer

## 0.1.12 — 2026-10-30

### New

- Add a browser tool set for agents over MCP
- Stream the agents' browser live in the Browser tab

## 0.1.11 — 2026-10-30

### New

- Connect OpenCode and Hermes over ACP by default

## 0.1.10 — 2026-10-30

### New

- Run Codex through its app server with live approvals

### Fixed

- Vary the request card header by the kind of request
- Use the chosen permissions for the sandbox in plan mode
- Lay out the mode and permission chips in one row

## 0.1.9 — 2026-10-30

### New

- Show MCP servers a Claude agent defines for itself
- Run a chat as one of the user's Claude Code agents
- Choose the agent a new chat runs as from @

### Look and feel

- Align reply rows with the prompt's text

### Fixed

- Keep the @ menu in view and open it where it fits
- Glide the typing cursor only along a single line
- Persist opened projects across launches
- Wait for Claude Code's MCP servers before listing them

## 0.1.8 — 2026-10-30

### New

- Read Claude Code's commands, subagents and MCP servers
- Show MCP servers that agents report themselves
- List agent commands and subagents, add /mcp and /usage

## 0.1.7 — 2026-10-30

### New

- Draw an animated typing cursor in text fields

## 0.1.6 — 2026-10-30

### New

- Show the update button only when an update exists

## 0.1.5 — 2026-10-30

### Fixed

- Restore prompt attachments when a chat re-syncs
- Align steps with the reply's left edge
- Make the code block Copy button copy

## 0.1.4 — 2026-10-30

### New

- Show a steered message immediately as pending

### Fixed

- Keep menus inside the window when their contents grow
- Let text fields handle Ctrl+Backspace

## 0.1.3 — 2026-10-30

### New

- Add per-agent on/off switches and a clearer agent card

## 0.1.2 — 2026-10-30

### New

- Answer a running agent live, steer it and queue messages
- Report what an agent refused because it could not ask
- Keep pane toggles fixed and animate pane transitions
- Replace system tooltips with themed in-app tooltips
- Order chats by recent activity
- Redraw the mark's stem as a dry brush stroke

### Look and feel

- Drop the focus ring and glow

### Fixed

- Push with the GitHub CLI's login in release.ps1
- Resume imported chats from their own workspace folder
- Read Claude Code's model menu from Claude Code itself
- Edit a sent prompt in place, keeping its attachments
- Align turn rows and count only background terminals

## 0.1.1 — 2026-10-30

### New

- Add semantic versions, update channels and release notes

## 0.1.0 — 2026-10-30

The first release.

### New

- Initial Lary workspace
- Track subagents and background tasks end to end
- Add appearance, behavior and sidebar options
- Add tabs, split view, drag and drop and usage settings
- Add model registry with context windows and prices
- Update sessions live from other tools' session stores
- Keep context menus inside the window
- Show model names, context and price in the picker
- Read turn state, queued prompts and images
- Treat sessions running in other tools as active
- Render every tool call, including MCP calls
- Turn @-mentions and /-skills into chips
- Animate streaming steps and scrolling
- Open the prompt timeline on hover
- Use each agent's own modes and permission settings
- Handle every Claude Code record type
- Handle every stream-json event from Claude Code
- Label task, cron and team tools
- Replace the loader glyph with a smooth spinner
- Use a fixed sort order and mark unread chats
- Reword tool steps and reasoning labels
- Import Claude Code mode, pull requests and relocation
- Show the pull request link in the chat header
- Show images returned by shell commands
- Import images from Gemini CLI chats
- Show one session per window with subagents as tabs
- Add keep/preview side panel tabs and background tasks
- Add collapsible session rail with a summary
- Update plan limits live from Claude Code events
- Re-import sessions when the importer version changes
- Drop a chat by pointer position instead of an options panel
- Record how full the model's context is
- Add a session rail with context, to-dos and changes
- Mark tool calls that never ran
- Replace the logo with a stencil L mark in two tiles
- Show prompt timeline cards on hover
- Add per-kind text sizes with stepper controls
- Show prompt image thumbnails above text, cap height
- Fit panel widths to the window on resizer double-click
- Magnify timeline dashes under the pointer
- Answer agent questions in the chat for every agent
- Stream tool calls live while the model writes them
- Forward subagent text, record its model and context
- Add background work chips, cards and panel
- Show agent terminals read-only in the Terminal tab
- Edit an earlier prompt in place
- Add Mark all as read
- Add a Button Corners appearance option
- Group chats by Project and Home, add Mixed grouping
- Highlight edit card previews by file language
- Install, update and uninstall as a regular Windows app
- Read each agent's own models, defaults and providers
- Pass reasoning effort and custom endpoints at launch
- Manage models per agent, synced with each agent

### Look and feel

- Order the model registry and keep names readable
- Pin edit card, soften shadows, fade above composer
- Remove the block caret after streaming text
- Make the background tasks card smaller and lighter
- Use the OpenAI mark for Codex
- Use Factory's own mark for Droid
- Span the chat header across the window over the rail

### Faster

- Avoid re-rendering the whole window on unrelated UI changes

### Fixed

- Keep scroll-to-bottom button above tall composer
- Remove band and shadow around prompt cards
- Apply removed colors when switching appearance presets
- Import queued Claude Code prompts that carry images
- Complete Droid session import
- Show one to-do card per message
- Complete OpenCode session import
- Offer sign-in when the provider rejects the key
- Show readable tool output, usage and running state
- Complete Pi session import
- Handle ACP terminal output, tool images and titles
- Complete Codex rollout import
- Complete Cursor session import
- Clean stream titles, MCP images, errors and resume usage
- Dedupe reconnect output and handle more stream shapes
- Keep list keys unique when a source repeats ids
- Handle Codex app attachments and git directives
- Inline local images in replies
- Report the real reason when a CLI fails
- Turn only git directives into notices
- Show pasted images whose file is gone by name
- Stop showing a finished reply as still being written
- Render empty reasoning blocks as a plain row
- Keep one view for a session and its subagent tabs
- Update imported sessions in place without false activity
- Prevent Back from getting stuck on a deleted session
- Lay out the background tasks card above the chips
- Stop failing follow-ups on the reported model name
- Label calls that were blocked, rejected or stopped
- Import each Cursor chat once
- File Claude "This computer" sessions under Home
- Do not run a session that is active in another app
- Detect a chat still running in Cursor
- Follow the folder an agent moved a session to
- Treat projects created inside scratch folders as projects
- Show the running agent's logo on the agent button
