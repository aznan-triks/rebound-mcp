<!-- changelog: en -->
# Changelog

All notable changes to this project are documented in this file.

## [3.70.0] - 2027-01-02 — A Real Start, a Lighter Window, 33 Themes

### Added

**Plain** :
- **A start screen that says what is happening**: server, internet link, projects (3 of 10, and which one), browser. A ball bounces on as each is really connected, then the screen shrinks to a small card.
- **27 new themes, 33 in all**: 22 dark and 11 light, from Blueprint and Night Drive to Newsprint and Retro Desktop, two of them high-contrast. Pick one from the gallery in Settings.

**Technical** :
- `/api/startup` reports the start as it goes (`rust/src/ui/startup.rs`); `interface/modules/startup.js` runs before `app.js`.
- A theme is one block of its own colours: scrollbars, resets and everything light themes share are derived once (`[data-theme]`, `[data-mode="clair"]` in `themes.css`, `mode` in `themes.json`). The contrast test now reads every theme of the list.
- `test-startup.js` notes what the page looks like at every frame of a start.

### Changed

**Plain** :
- **Much lighter at rest.** With ten projects open, the program itself uses about twenty times less processor, and ten hidden console processes are gone (about 60 MB). A blinking dot no longer makes the whole window draw itself again. Nothing was removed.

**Technical** :
- On Windows a process is asked about by its number (`OpenProcess`) instead of reading the whole process table for each project. Project servers share the hidden console of the window.
- No `backdrop-filter` on the bar and the cards: the page behind them is still, so it showed nothing (0.003 % of the pixels differ) but forced a full redraw at each step of any animation.
- Background alerts ask all projects at the same time.

### Fixed

**Plain** :
- **rebound-mcp no longer opens a dead browser window when it starts.** Started while it was still closing, it opened Edge or Chrome on a server about to stop. It now waits, then opens its own window.
- The window no longer flashes: first image in your theme, your language and your tab, instead of English, then French, then another tab.

**Technical** :
- A native start never goes through `open_app_window()` (`rust/src/ui/launch.rs`); `/api/show-window` says whether the window is starting, open, closing or absent. A start lock covers the check up to the moment the new server is written down, and a closing process only forgets its own record.
- The page is sent with its theme, mode, language and tab (`first_page()`); the window takes the theme's background before the page is there.

## [3.69.0] - 2027-01-02 — One Section per Agent

### Added

**Plain** :
- **Several agents on the same project now each have their own section in the Multi view**: their file, cursor, terminal, activity and number of calls, with a colour that is the same in Solo. Three chats opened by a lead agent give three sections. The Multi view is offered as soon as one project has two agents.
- **Each agent is called by its conversation**: "Gemini · Mobile menu" instead of "Gemini #2". For a tab that rebound-mcp opened itself, the name is the title of the conversation shown by the browser.
- **Who is who in the Browser tab**: tabs are grouped by browser profile, and each one says its chat, its site, the account it is signed in with, and the project an agent works on from it. The same line stands above the picture. The Studio names the profile on each agent too, even when there is only one.
- Actions that do not say where they come from go to a section named "unnamed chat", never to another agent.
- **After this update, refresh the rebound-mcp connector in your chat** (or remove and add it again): the sites keep the old list of tools, which does not ask for the name.

**Technical** :
- Web chats open a new MCP session for almost every call, so a session is not an agent. Every tool now asks for `conversation`; it is removed from the arguments before any tool or hook sees them, and it is the identity used for calls, scene, changes, worktrees and context (`rust/src/mcp/conversation.rs`). A call without it is accepted as before.
- `web_agent_sessions` spawn gives each worker a role no other worker has and tells it to sign its calls with it, which links the agent to its tab (`tabId` in the session list).
- `agentsDuProjet()` and `agentDeLAction()` in `interface/scene-logique.js`; `test-agents.js` runs three interleaved chats against the real server and window.

### Changed

**Plain** :
- **The Browser tab only lists the tabs where rebound-mcp is**: Gemini, Claude, AI Studio, DeepSeek and Qwen chats. Your other tabs never appear, and cannot be shown or used from rebound-mcp. A tab that goes to another site leaves the list until it comes back.
- **+** opens a new chat on the site you pick, in the profile it stands next to.

**Technical** :
- A tab is listed once its injected script has answered (`AiStudioManager::injected_tabs()`, or `injectedOnly` asked to the extension), not from its address alone. `/api/browser/tabs`, `/live` and `/act` all refuse the others (`rust/src/ui/browser_tabs.rs`, `may_use_tab()`).
- A profile is read from the browser windows on Windows; elsewhere, or in doubt, it is said to be unknown rather than guessed.

### Fixed

**Plain** :
- A second chat on the same site now receives the project context. Only the first one did.
- In the Multi view, the name of the open file is shown as soon as the agent writes, not after the animation.
- Agents first seen through an action no longer all get the same colour.

## [3.68.0] - 2027-01-02 — Your Open Browser, Inside rebound-mcp

### Added

**Plain** :
- **New Browser tab (Alt+5)**: switch on a tab of your Chrome, Edge or Brave, the one that is already open, and it is shown live and usable right there. Click, type, scroll, go back. Your browser stays where it is, even minimized, and the tab you have in front of you does not move.
- **Only the tabs you switch on are shown.** In the page: **Show in Rebound**, in the rebound-mcp panel or the extension's window. In rebound-mcp: one click in the list of your open tabs. The cross stops showing a tab without closing it, and the choice stays after a restart. A button brings the real browser forward for what a picture cannot show (drop-down lists, menus, downloads).
- A browser linked only by the extension (Firefox) shows its list of tabs, without the picture: Firefox does not allow it.

**Technical** :
- `rust/src/ui/browser_view.rs`: `/api/browser/tabs`, `/api/browser/live` (event stream of `Page.startScreencast` pictures, or screenshots when none comes) and `/api/browser/act`. A tab that was not chosen is refused (`rust/src/aistudio/shown_tabs.rs`, choice kept in `shown-tabs.json`). They reuse the connection the browser already approved, with a protocol session of their own, closed with the view. Refused to read-only viewers.
- `interface/modules/browser.js` is loaded on demand; nothing runs while the tab is not shown. Alt+1 to 4 did not change.
- `test-browser-view.js` drives two real browsers: real clicks and keys go into the picture, the result is read in the other one.

### Changed

**Plain** :
- **One "Record" button in the Studio.** It asks what to record: what happens now, or the replay, with its number of steps, its length, the speed and the starting step. When there is nothing to replay, it says why. Your recordings are behind **Videos**, next to it.
- **The video shows the work only**, not the bar with the recording buttons. Pausing the recording also pauses the replay, so no step is missing. The replay of the Multi view can be recorded too.
- The step shown has its own line under the timeline, with the whole width of the bar.

### Fixed

**Plain** :
- **Studio in a small window**: the list of changes is readable again (latest first, file name first), the activity strip and the row of places no longer overlap, tab names and menus are no longer cut.
- **Agent labels** no longer cover each other or the bottom bar: the last agent to move shows its sentence, the others their name.
- **The agents badge at the top is clickable while agents work**; it looked like a button loading and ignored clicks.
- An agent is no longer named after a piece of a command it ran.
- Folders that only hold one folder share one row in the file tree, and the number of files is the same everywhere. "1 call", "2 calls": numbers agree with their word.
- **Firefox works again on Google AI Studio, DeepSeek and Qwen.** The extension loaded, said it was connected, and did nothing there.
- **Firefox installed by Flatpak**: the extension is now one file to download (**Integrate > Browser bridge**). That version only reads the file it is given, so the extension loaded empty.
- **A browser no longer appears twice** in the list (Chrome, Edge, Brave and Firefox).
- **rebound-mcp keeps the same local address from one start to the next**, so the Firefox extension and the Tampermonkey script find it again after a restart.
- Open pages take the new bridge right after an update.

**Technical** :
- `#barre-agents-pill` used the class `en-cours`, which is the loading state of every button; `.studio-map` kept a `bottom` offset from when it floated; `.chg-item` could shrink. `test-ui-browser.js` 6e2 measures all of it at 984x903, 6f the recording menu and the cropped area.
- `remember_target()` and `shorten_tool_target()` in `mcp.rs`; `accorder()` in `app.js` for plurals.
- Firefox content scripts have a global object that is not `window`: the shared modules are now published on both.
- `getExtensionClientId()` ran several times at once and gave several identities to one browser.
- `/api/extension/rebound-mcp-firefox.xpi`, built by `rust/src/aistudio/firefox_package.rs`; the port is kept in `ui-port` unless `--port` or the settings give one.
- `test-firefox-bridge.js` runs the extension in a real Firefox; `BRIDGE_VERSION` is now tied to the version by a test.

### Known Limits

- Firefox forgets an extension loaded this way when it closes, until the extension is signed by Mozilla. The Tampermonkey script stays.

## [3.67.1] - 2027-01-02 — The Closing Message Goes Out at the Limit

### Fixed

**Plain** :
- **"Limit reached" no longer leaves a Gemini chat without its closing message.** Gemini keeps that banner on screen even when a lighter model still answers; Auto believed the banner and waited for the reset. It now sends the closing with the lightest model, then puts your model back.
- **Open chats take the new Auto right after an update**, without reloading the page.

**Technical** :
- `takeFreeModel()` keeps the first usable model (`unsure`) when the banner never clears; `currentRateLimit()` ignores the banner while that model writes the closing. If it does not answer either, Auto waits for the reset and resumes the work.
- `AUTOCONTINUE_VERSION` had stayed at 3.65.1, so mounted pages refused the newer script; a test now ties it to the manifest version.

## [3.67.0] - 2027-01-01 — Agents Know Who and Where They Are

### Added

**Plain** :
- **Each agent is told who it is and where it works**: its name, its conversation, its project, its tab, and the browser profile that tab belongs to. It no longer has to guess.
- **Two cases it can no longer mix up**: an agent of its own kind is invoked beside it, in its own profile; any other site it opens goes to the profile you chose in **Settings > AI, MCP & Tools > Browser profile for agents' tabs**.

**Technical** :
- `rust/src/web_agent_sessions/identity.rs`: `you` in `detect_surface` and `list`; the same facts open the server instructions, the first tool answer and `get_current_project`.
- `profiles.rs`: `learn()` reads the profile of each window from its taskbar identity (Windows), so tabs open in the background at once instead of asking the browser for a page first. Two profiles that cannot be told apart are left unknown.

### Changed

**Plain** :
- **Setup Harness adapts to your setup**: it lists the AI tools found on your machine (Claude Code, Gemini, Antigravity, Codex, Cursor, Windsurf, OpenCode...) and completes only what these need, instead of assuming Claude Code.

**Technical** :
- `rust/src/harness_setup.rs` and `harness_setup.md`: the skill is now written for any tool, and ends with what was detected (names, sizes and counts, never contents).

### Fixed

**Plain** :
- **The everyday browser is found again by its number**: rebound-mcp gave agents the number of your browser, then answered "no browser" when they gave it back.

**Technical** :
- `cdp_endpoints_on_port()` (`rust/src/aistudio/discovery.rs`), shared by `web_agent_sessions` and `browser_upload`: an explicit `cdp_port` also matches a browser that only writes `DevToolsActivePort`. Automatic reconnection is unchanged.

## [3.66.1] - 2027-01-01 — No Automatic Stop Without the Closing Message

### Fixed

**Plain** :
- **Auto-Continue no longer stops before its closing message**: when the quota jumped to 98-100% during one long answer, it switched off at once, with nothing saved. It now sends the closing first, then stops.
- **At "Limit reached" on Gemini, the closing goes out anyway**: Rebound takes a free model that still answers (never a paid one), has the session saved, then puts your model back. If none answers, it waits for the reset and goes on.
- The closing also goes out before Auto stops for repeated answers, too many errors or a lower model, and again if it got no answer.
- A message swallowed by the limit no longer leaves Auto waiting for ever after the reset.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`: `closingBeforeStop()` is applied to every decision of `classifyTurnState()`; the last allowed turn is always the closing.
- `takeFreeModel()` / `putModelBack()` drive the Gemini model menu and check that the banner is gone before anything is sent; one search per limit, none in Safe mode or when the closing is switched off.
- Work messages ask to note the state and the lessons before `[REBOUND_DONE]`.

## [3.66.0] - 2026-12-31 — Agents Open Their Tabs Where You Say

### Added

**Plain** :
- **Choose the browser profile where agents open their tabs**: until now a tab always opened in the profile of the chat that asked for it. **Settings > AI rules > Browser profile for agents' tabs** sends AI Studio, DeepSeek and Qwen tabs to the profile you pick.
- If that profile cannot be found, nothing opens and the agent is told so: never a tab in another profile instead. Gemini, Claude and ChatGPT workers stay beside their chat, where their connector is set up.

**Technical** :
- `rust/src/web_agent_sessions/profiles.rs`: setting `agentTabsProfile` and `profile` argument of `web_agent_sessions` (`spawn`); the name is looked up in the browser's `Local State`, and the answer names the profile used.
- The first tab goes through the running browser (`--profile-directory`) with a marked page, so no other new tab can be taken for it; the next ones open in the background behind a page of that profile.

## [3.65.1] - 2026-12-31 — Your Browser Asks Once, and You Keep Your Window

### Security

**Plain** :
- Rebound only answers the "Allow remote debugging?" question of the browser it is connecting to, never another one's.
- **Stopping a command stops all of it**: its next part could still run now and then on Windows, after a time limit or a **Stop**.
- A blocked name no longer blocks a project stored below a folder of that name.

**Technical** :
- `rust/src/aistudio/windows_cdp.rs`: the approver always filters on the target process, and brings the prompt in front only when the user is at rest.
- `rust/src/platform.rs`: `kill_process_tree()` ends parents first; `taskkill /T` ended the current child first, and the shell went on with `& next`.
- `rust/src/security.rs`: `matches_rule_pattern()` ignores a match that comes only from the folders above the project (`root_above()`), except for full paths.

### Changed

**Plain** :
- **An agent that wants help stays on the AI site you use**, instead of opening ChatGPT, Claude or Qwen on its own. Your own guards now also run when an agent opens a tab, sends a file to a page or moves the mouse.

**Technical** :
- `rust/src/hooks.rs`: `heard_as()` offers a tool without a built-in twin as `mcp__rebound__<tool>` too, so a hook on `mcp__.*` hears it. `rust/src/tools.rs`: `web_agent_sessions` says which site to use.

### Fixed

**Plain** :
- **Chrome and Brave ask "Allow remote debugging?" once, no longer at every restart or update of Rebound**: a small helper keeps the approved connection for 10 minutes at most while Rebound is away. **Disconnect** closes it at once.
- **The browser no longer jumps in front of what you are doing** when it asks, or when an agent opens a tab or a page: your window comes back. Automatic connections wait for a quiet moment and leave a second browser started by a tool alone.
- **What you type and choose stays**: text typed right after opening a file in the Studio editor is no longer wiped by a slow second load, and settings changed quickly, at the same time or just before closing the page are all kept. **Copy link** copies at once.
- **Rebound no longer slows the computer down after hours of use**: a script that watches the browser's banner could run for ever, one processor core and several GB of memory with it.

**Technical** :
- `rust/src/aistudio/browser_link.rs`: the hidden command `browser-link` owns the WebSocket to a prompted browser and relays it to one app at a time over loopback (random token, `Origin` refused); a close frame ends it.
- `rust/src/aistudio.rs`: `choose_background_prompt()` decides whether the watcher may ask; `Target.createTarget` gets `background: true` unless the user clicked. `rust/src/focus_guard.rs` gives the front window back (Windows only).
- `rust/src/aistudio/windows_cdp.rs`: a window closed during the scan ends the list (`First-Node`, `Next-Node`) and the approver goes on; `run_hidden_powershell()` has a time limit.
- `rust/src/config.rs`: `settings_lock()` covers reading and writing the settings, between threads and programs; `set_ui_prefs_batch()` writes under its own lock.
- `interface/app.js`: `garderPreference()` saves choices one at a time and `avecChoixRecents()` keeps them over an older answer; an unanswered choice leaves with the page (`pagehide`); `syncIdePourFichier()` keeps the draft. `modules/integrate.js`: same order for the browser settings.
- Tests: `every_rust_file_is_published` (the public source has all its test files again), a CI run shows every failure, page checks wait for the page.

## [3.65.0] - 2026-12-31 -- A Full Check-up: Nothing Lost in Silence, Nothing Sent to the Wrong Place

### Security

**Plain** :
- **With the shell off, an AI can no longer get a command run through the back door**: it cannot create or change your project's hook files, a task you declared only runs by itself with the arguments you declared, a server defined inside the project always asks first, and a project's Git settings can no longer launch a program when the AI looks at the status or the changes.
- `git_diff` no longer shows protected files, and `git_commit` leaves new secret files out and says so.
- In "safe" mode, the folders around and inside your user profile (such as `C:\Users` or AppData) now need your click.
- What you allow in one project no longer applies to the next one.
- On Windows, a file name that ends with a dot or a space is refused: it could open a secret file under another name.

**Technical** :
- `rust/src/hooks.rs`, `rust/src/tools.rs`: hook files and the scripts they name are read-only for the agent when the shell is off or sandboxed; in a sandbox, hooks changed during the session are not run on the host.
- `rust/src/security.rs`: `run_host_git()` checks filters, includes and external programs before any host Git command (Git LFS as written by `git lfs install --local` is accepted); `refuse_trailing_dot()`; a dangling link is judged by its target.
- `rust/src/tools.rs`: `is_declared_task()`, `request_ext_server()`, `AccessStore::reset_for_new_project()`, `ToolContext::switch_project()`; `manage_worktree` changes are refused in read-only mode.

### Fixed

**Plain** :
- **A click always acts on the project and the file you see.** Delete, undo, "undo all" and "remove from folder" keep the project shown when you clicked, even if the selection changes before you confirm. A stopped project is shown as stopped, never with the data of another one.
- **Nothing you type is lost.** Unsaved drafts are kept when you change tab, file or project, when you rename, and while a save is running. If an agent changed the file meanwhile, you are warned and you choose.
- **"Saved" is only said when it is true.** Access answers, settings, notifications, copies, AI Studio preferences and the session list now report their failures, and the button works again.
- **Settings are safer**: "Inherit" and "Copy" ask first, the network form saves only what you changed, and a failed read can no longer erase your configuration.
- **A video whose upload fails is saved to your downloads** instead of being lost.
- **Multi view**: folders stay as you left them, a clicked tab shows its file, and a file that cannot be read no longer triggers endless requests.
- **Readable in all six themes**: badges, warnings and errors have enough contrast, and nothing is cut in a 300 px window.
- Menus stay under their button, Escape closes them, and changing the language translates the whole page.
- **A file you open while the project is still loading stays on screen** instead of being replaced by the last file an agent touched.
- **An action on a stopped project no longer reaches another one** that took its place, and "stopped", "restarted" or "removed" is only said once it is true.
- **Public links repair themselves in peace**: repeated failures wait longer and longer again, waking from sleep is no longer confused with a long repair, and reinstalling keeps the public addresses of your other programs.
- **Accents in your settings survive an update of the Windows installation**, and damaged settings never replace their last good copy.
- "Undo all" takes back every change, not only the last eight.
- The sandbox countdown is now carried out: the sandbox really stops when it reaches zero.
- Several alerts at the same moment make a single Windows notification.
- Restoring a backup keeps the read-only access of this computer, and a preference that could not be saved is said.
- A program planted in a project folder can no longer run in place of an installed one when a declared task, a code server or an MCP server starts.
- **No more silent loss**: damaged settings, project lists or plans are never overwritten, a write that fails half-way puts everything back, and a work copy that holds unsaved or ignored files is kept.
- If your settings file cannot be read, the AI can still read files but not write, and the message says which file to repair. A settings file saved by Notepad works.
- If an agent's own work copy disappears, it gets an error instead of writing into your main folder.
- Moving the data folder takes your recordings, transcripts and preferences along; a factory reset only removes Rebound's own files.
- Studio keeps the line endings of your files and refuses to damage text that is not UTF-8.
- Stopping the sandbox no longer closes Docker Desktop or WSL, and stopping the server stops its background jobs.
- A search that was cut short says so, and code diagnostics no longer answer "0 problems" before the check is done.
- A patch that changes the same file twice applies both changes; importing an old session keeps it.
- Approvals and settings that could not be saved now say so.
- **A web page can no longer drive your project**: only the real chat sites are accepted, and a tab that leaves the site is cut off at once.
- **Nothing runs twice and nothing goes to the wrong place**: when Rebound cannot tell which project, tab, browser or account is meant, it refuses and lists the choices. When it does not know whether a message left, it says so and never sends it again.
- **No more false account alerts**: a question, a draft or an answer that mentions a ban or a captcha no longer locks an account for 24 hours. A real alert now stops every agent of that account.
- **The AI Studio panel starts again**, your draft is never erased or sent for you, and Stop really stops.
- **Answers come back whole**, with their line breaks and their end.
- **A stuck external tool server no longer blocks the others**, and it always works in the folder of the current project.

**Technical** :
- `interface/app.js`: project actions capture their port when clicked; late `/api/mcp`, scene and preview answers are dropped; editor drafts are keyed by project and file and compared with the content on disk before a save.
- `interface/modules/integrate.js`: no write before a successful read; only changed network fields are sent; swarms get the full project path.
- `interface/app.css`, `interface/themes.css`: undefined variables removed, state colours moved to theme tokens (`--alerte-texte`, `--info-texte`, `--danger-texte`…).
- `interface/textes.json`: size units and leftover hard-coded texts translated; four misleading texts corrected.
- Tests: `test-ui-browser.js` section 8 (one check per defect; `REBOUND_QA_ONLY` runs some of them, `REBOUND_QA_INTERFACE` runs them on another copy of the interface), `test-scene.js` texts.
- `interface/app.js`: the first scene answer no longer takes over a file the user already opened; live follow is kept when the server restarts.
- `rust/src/ui/permanents.rs`, `rust/src/platform.rs`: `runs_here()` matches a project by port and folder everywhere, `stop_permanent()` waits for the process to end, crashed ones are reaped on Linux and macOS; one lock for the project list.
- `rust/src/ui/funnel_health.rs`, `rust/src/tunnel.rs`: the repair delays are kept between rounds, every `tailscale` command has a time limit, the configured port is honoured, the lock of a slower owner is never taken.
- `rust/src/config.rs` `keep_backup()`; `rust/src/ui.rs` `activeChangeIds`, `set_ui_prefs_batch()`; `rust/src/native_ui.rs` `one_notification()`; `rust/src/supervisor.rs`: one idle watcher at a time, also started by the window; `rust/src/aistudio.rs` goes through `run_host_git()`; `NoDefaultCurrentDirectoryInExePath` for `npx`-like programs in `jobs.rs`, `lsp.rs` and `mcp_hub.rs`.
- `installer/`, `install.sh`, `reglages/donnees.ps1`: UTF-8 everywhere under Windows PowerShell 5.1, damaged settings stop the installer, only Rebound's own public routes are removed.
- Tests: `rust/tests/ui_server.rs`, `rust/src/ui/tests.rs`, `reglages/test-donnees.ps1`.
- `rust/src/config.rs`: `read_json_text()` drops the byte order mark; `settings_problem()` blocks writing tools; rules are read field by field; one shared list of data files for migration and reset.
- `rust/src/history.rs`: `roll_back()` restores from the snapshot; links are copied as links.
- `rust/src/worktree.rs`: no fallback to the base folder; ignored files count as work to keep.
- `rust/src/jobs.rs`, `rust/src/server.rs`: `kill_all()` on every exit path; UTF-8 characters cut between two reads are rejoined; a finished job keeps its result.
- `rust/src/lsp.rs`: old diagnostics are dropped on change and late reports about an older version ignored.
- `rust/src/hooks.rs`: a hook past its time limit is killed. Host Git calls answer within 30 s and stop after 5 minutes.
- `rust/src/sandbox.rs`: `stop` only removes the sandbox containers; `--keep-docker` no longer has an effect.
- `rust/src/project_tools.rs`: the download cache is kept per repository and version.
- Tests: `rust/tests/server_defects.rs`, `rust/tests/server_defects_minor.rs`.
- `rust/src/aistudio.rs`, `rust/src/aistudio/`: exact host check for targets, frames and calls; explicit project required; frame-safe CDP reads; idempotency key includes the conversation; expired extension commands withdrawn; swarm isolation limited to workers; blocked files left out of packs; `needsApproval` enforced.
- `rust/src/aistudio/account_guard.rs`: locks merged between processes under a file lock, keyed by site and account.
- `rust/src/web_agent_sessions.rs`, `rust/src/browser_upload.rs`: slots reserved before a tab opens, extension and CDP tabs compared together, "State unknown" outcomes, whole-word effort check, sessions detached.
- `rust/src/mcp_hub.rs`: one process per server and folder, no resend of `tools/call`, calls capped at 60 s, paged `tools/list`, launcher children stopped, arguments quoted safely on Windows.
- `extensions/aistudio-bridge/`: conversation and Stop checked after every wait, tool calls of old turns never replayed, account and flood notices read outside the chat text.

## [3.64.1] - 2026-12-31 -- Alerts Keep to One Line, and a Failed Update Repairs Itself

### Fixed

**Plain** :
- **Alerts no longer pile up over the Studio.** With several projects open, each idle agent added a line that stayed until you closed it, and the Studio shrank little by little. All alerts now share one line: "+N" opens the others over the page, and one button closes them all.
- **Alerts leave by themselves** once they have been in front of you for 20 seconds. They wait while you are away, and closed ones do not come back after a reload. A broken public link stays for as long as it is broken.
- **"Cannot move running binary aside: Access denied" is gone**: updating from the command line while the window was open left the window unable to update itself.
- **A failed update no longer leaves your projects stopped**: the ones it had stopped start again.

**Technical** :
- `interface/app.js`, `interface/app.css`, `interface/index.html`: `#alertes-fil` holds the live alerts and the notices in a fixed 42 px line (`majFilAlertes()`); `vieillirAlertes()` counts only the time an alert is really on screen in a focused window; dismissed keys are kept in `localStorage`.
- `rust/src/updater.rs`: `free_backup_path()` picks another name while `<exe>.old` is still running; `cleanup_old_binary()` removes every leftover; staging is serialized. `rust/src/ui/updates.rs`: `restart_after_failed_update()`, for updates and rollbacks.
- `rust/src/config.rs`: unit tests use a temporary data folder instead of the installed app's.
- `.github/workflows/ci.yml`: a duplicated `if:` made GitHub reject the whole workflow; `rust/tests/repo_guards.rs` now refuses duplicated keys.
- Tests: `test-ui-browser.js` 6i and 6l, `updater::tests::an_old_binary_still_running_does_not_block_the_next_update`, `repo_guards::workflows_have_no_duplicated_key`.

## [3.64.0] - 2026-12-31 -- Alerts Say Why, and Closing Sessions Keep What They Learned

### Added

**Plain** :
- **The window now says why it flashed**: each alert stays under the top bar, with its time and reason, until you close it. Closing one keeps the others, and none covers a button.
- **The agent's card is outlined** while its alert is active, and only that agent's, even when two conversations have similar names.
- An alert already shown in the top banner is not repeated; if it ended while you were away, you still find it when you come back.
- **When a session closes by itself** (usage limit, full context, turn limit), the AI is now asked to write down what it learned: which mistake, why, and what to do instead. The next session does not pay for it twice.

**Technical** :
- `rust/src/platform.rs`, `rust/src/native_ui.rs`, `rust/src/ui.rs`, `rust/src/ui/tray_alerts.rs`: the last 20 alerts are kept with their banner key and MCP session id, and served by `/api/notices`.
- `interface/app.js`, `interface/app.css`, `interface/index.html`: `#alertes-page` groups the banners and the notices in the page flow; `marquerAgents()` matches the session id, or the exact chat title.
- `extensions/aistudio-bridge/autocontinue.js`, `protocol.js`: the eleven closing messages (English and French) start with the lessons step; at the hard turn limit, where tools are off, the lessons go in the reply.
- `EASY_MCP_NO_OS_NOTIFY=1` turns desktop notifications off and `EASY_MCP_NO_UPDATE_CHECK=1` the periodic update check; the test suites use both.
- Tests: `test-ui-browser.js` 6i to 6k, `test-aistudio-bridge.js` 114, `rust/src/ui/tests.rs`.

### Fixed

**Plain** :
- In full-screen Studio, approval requests and alerts were hidden behind the page; they now stay on top.

## [3.63.7] - 2026-12-30 -- Accurate Browser Targeting for Multi-Browser Sessions

### Fixed

**Plain** :
- A missed status read no longer repeats the same alert.
- **Spawning parallel AI sessions no longer opens in the wrong browser** when Chrome, Brave, Edge, or another browser are open side by side. Asking your active chat to invoke a different AI service (e.g. Claude or DeepSeek from Gemini) stays in your current browser and profile instead of silently falling back to Chrome.
- **Browsers using Direct CDP are no longer hidden** when another browser has the Rebound extension connected: tab discovery (`detect_surface`, `list`, `browser_upload`) now sees both together and picks the browser you are actually working in.
- **Brave, Edge, and Vivaldi keep their real browser name** instead of being mislabeled as Chrome over HTTP CDP or inside the MV3 extension service worker.

**Technical** :
- `rust/src/web_agent_sessions.rs`: added `resolve_spawn_parent_index()` so `spawn` no longer filters the parent tab by the child's target `surface` and fails closed on missing `parent_target_id` or multi-browser ambiguity instead of falling back to `browsers[0]` / `matched_clients[0]`; added hybrid Extension + CDP discovery and deduplication (`collect_extension_tabs_snapshot()`, `merge_extension_and_cdp_tabs()`); fixed `check_spawn_parent_ambiguity()` to track per-browser identity via `tab_browser_identity_key()` across both `ext:<clientId>` and `cdp:<port>`; weighted `mcp_connector` (`classify_mcp_connector_for_project()`) and `foreground_browser` in `score_parent_tab_candidate()`.
- `rust/src/aistudio.rs`, `rust/src/aistudio/discovery.rs`, `rust/src/platform.rs`, `rust/src/tools.rs`, `rust/src/browser_upload.rs`, `extensions/aistudio-bridge/background.js`: made `has_live_extension_stream()` and `pick_extension_client_key()` fail closed on explicit non-`"auto"` targets; honored `selected_browser` strictly across extension and CDP (`pick_active_ctrl_tx_strict()`) in `open_surface_tab()`; preserved real process/hint browser labels in `resolve_http_cdp_browser_label()` / `probe_http_cdp_port()`; added Windows `foreground_browser_info()`; merged CDP tabs into `browser_upload` extension `list_tabs`; checked `navigator.userAgentData.brands` in `detectExtensionBrowserName()`.
- `rust/src/web_agent_sessions.rs`, `rust/src/aistudio/tests.rs`: added unit regression tests `browser_targeting_fixes_cross_surface_spawn_extension_ambiguity_connector_scoring_and_hybrid_merge` and `strict_extension_targeting_and_http_cdp_browser_label_preservation`.

## [3.63.6] - 2026-12-30 -- Hooks See What Is Being Written

### Fixed

**Plain** :
- **Your project hooks now see the text an AI is about to write**, not just the file name. Checks that look for a secret, a banned word or a known mistake work with web AIs as they already do in Claude Code.

**Technical** :
- `rust/src/tools.rs`: `PreToolUse` input carries `content` for `write_file`, `write_files` and patch creations, and `old_string` / `new_string` for `edit_file` and `apply_patch`, plus an `edits` array when one call holds several edits.
- `rust/src/hooks.rs`: sending the input now counts toward the hook timeout, so a hook that never reads a long text cannot hang the call.
- `rust/tests/mcp_security_git.rs`: every write tool is refused by a hook that reads the text, and nothing lands on disk.

## [3.63.5] - 2026-12-28 -- macOS Binaries Are Back

### Fixed

**Plain** :
- **macOS downloads are published again** (Apple Silicon and Intel). The releases since 3.58.1 shipped without them.

**Technical** :
- `.github/workflows/release.yml`, `.github/workflows/ci.yml`: macOS jobs run on `macos-15-intel`, which cross-builds arm64; hosted arm64 jobs were never assigned a runner. CI timeout raised to 45 minutes.
- `rust/src/virtual_mouse.rs`: Windows-only key chord helpers no longer fail `-D warnings` builds on Linux and macOS.
- `test-ui-browser.js`: tooltip and changelog checks no longer depend on window focus or refresh timing.

## [3.63.4] - 2026-12-27 -- Reliable Auto-Link for chrome://inspect Browsers

### Fixed

**Plain** :
- **Checking Auto-link on Chrome/Brave now actually links browsers using `chrome://inspect/#remote-debugging`**: when both per-browser **Auto** and **Auto-approve popup** are enabled (and no unpacked extension is active for that browser), rebound-mcp now links automatically on startup or when a new browser opens — at most once per browser process so clicking **Unlink** or dismissing a dialog never spams popups.
- **Startup auto-link checks every browser you ticked** instead of only whichever browser was last selected.
- **Clear UI hint**: if **Auto** is ticked on a `chrome://inspect` browser while **Auto-approve popup** is off, Integrate explains how to enable zero-click auto-linking.

**Technical** :
- `rust/src/aistudio.rs`, `rust/src/aistudio/tests.rs`: updated `should_watcher_attach_endpoint()` to permit opt-in `DevToolsActivePort` background attach when `explicitly_auto_linked && auto_approve_cdp_prompt && !has_live_ext`; stored `source` on `BrowserConnSlot` so `disconnect_browser()` applies 24h per-PID backoff on `DevToolsActivePort` (60s on `http:`); added `startup_connect_browser_target()` and `save_prefs` gating in `connect_auto_inner()` so `start_persistent_background()` checks all `autoLinkBrowsers` without overwriting `prefs.browser`; cleared `failed_backoff` in `update_prefs_inner()` when `autoApproveCdpPrompt` is newly enabled or a browser is added to `autoLinkBrowsers`.
- `interface/modules/integrate.js`, `interface/textes.json`: tracked `source` in `renderBrowserDiag()` and added `ui.integrate.ais_autolink_needs_autoapprove`.
- Added unit tests `auto_link_devtools_active_port_requires_opt_in_and_respects_manual_unlink_backoff` and expanded `multi_profile_watcher_detects_new_chromium_instances_and_promptless_http_with_extension`.

## [3.63.3] - 2026-12-27 -- Notification Security Fix & Reliable Account-Risk Alerts

### Security

**Plain** :
- **A notification can no longer run commands on your Windows PC**: the text of a notification (which can come from an AI reply) was pasted into a PowerShell script, so a crafted typographic apostrophe could execute code. Please update.

**Technical** :
- `rust/src/platform.rs`: the toast script is now a constant; title and body are passed as environment variables and inserted with `CreateTextNode`. `notify-send` arguments follow `--`.

### Fixed

**Plain** :
- **Notifications containing a typographic apostrophe are no longer lost** (common in French).
- **Account-risk alerts have their own title, still fire when Ask-mode notifications are off, and fire again if the risk comes back**.
- **A run of failing tool calls raises one alert instead of one per new failure**.
- Linux and macOS no longer leave a zombie process behind each notification.

**Technical** :
- `rust/src/aistudio.rs`, `rust/src/aistudio/prefs.rs`, `rust/src/ui.rs`, `interface/textes.json`: risk reasons obey only the master switch and map to four new titles.
- `extensions/aistudio-bridge/autocontinue.js`: page-evaluation risk keys are cleared once the banner is gone.
- `rust/src/ui/tray_alerts.rs`, `interface/app.js`: alert collection split into small functions; error streaks keyed by session; access-request alerts shared by the solo and multi views.
- Tests added in `rust/src/ui/tests.rs`, `rust/src/aistudio/tests.rs` and `rust/src/platform.rs`.

## [3.63.2] - 2026-12-27 -- Gemini Web Worker MCP Connector Auto-Binding & Atomic Long-Prompt Integrity

### Fixed

**Plain** :
- **Spawned Gemini Web workers now automatically attach the project's `@Rebound Mcp/<project>` connector**: when `web_agent_sessions` spawns a parallel Gemini Web worker (or sends the first prompt to a blank `/app` tab), it now inspects the parent Gemini tab's active `[data-at-mention-chip]` connector (falling back to the project slug, name, and known aliases) and prepends `@Rebound Mcp/<name>` (except in 1-shot tool-free mode) while verifying that Gemini's Quill editor actually converts the mention into an active MCP connector chip before submitting.
- **No more scrambled long prompts on Gemini Web (`> 3,500` chars)**: replaced chunked `Input.insertText` splits (which triggered mid-prompt caret jumps in Gemini's Quill inline-chip/linkification editor and scrambled the end of long prompts) with a single atomic insertion, and upgraded pre-submit verification across both CDP and Extension transports to check prompt head, prompt tail, tail ordering, and minimum length (retrying once on mismatch instead of sending corrupted text).

**Technical** :
- `rust/src/web_agent_sessions.rs`: added `normalize_gemini_mcp_mention()`, `build_gemini_mcp_mention_candidates()`, `prompt_has_leading_gemini_mcp_mention()`, `strip_leading_gemini_mcp_mention()`, `is_blank_gemini_new_chat_url()`, `extract_prompt_verify_anchors()`, `js_check_composer_chip_script()`, `focus_and_insert_atomic()`, and `send_prompt_to_tab_with_connectors()`; extracted `mcpConnector` from `[data-at-mention-chip]` in `js_caller_probe_script()` and `CdpTab`; wired `connectorCandidates`, `connectorMention`, and `connectorChipVerified` into both extension and CDP `spawn`/`send` paths; upgraded `js_submit_composer_script()` and `js_verify_submitted_script()` to strip zero-width/BOM chip markers (`\u200B-\u200D\uFEFF`) and verify head + tail + tail order + >= 85% length; added unit + mock CDP test `gemini_web_spawn_binds_mcp_connector_chip_and_inserts_long_prompt_atomically`.
- `extensions/aistudio-bridge/background.js`: added `mcpConnector` detection to `EXT_PROBE_TAB`; upgraded `EXT_SEND_PROMPT` to bind `connectorCandidates` on Gemini Web (polling for `[data-at-mention-chip]` and falling back across candidates), wait for async Quill `paste` hydration, verify head + tail + tail ordering + length via `verifyTextIntegrity()`, and return `connectorMention`/`connectorChipVerified`.
- `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `rust/Cargo.lock`, `extensions/aistudio-bridge/{manifest.json,manifest.firefox.json,content.js,autocontinue.js}`: bumped to `3.63.2` and added bridge test `#113`.

## [3.63.1] - 2026-12-27 -- Reliable Tailscale Root Route Removal, Multi-Profile Chrome Auto-Integration & Gemini Rate-Limit Pause/Wrap-Up Fix

### Fixed

**Plain** :
- **Reliable removal of blocking Tailscale root `/` routes (with clear Linux diagnostics)**: clicking **Remove dead root route /** now tries both `tailscale funnel --https=443 --set-path=/ off` and `tailscale serve --https=443 --set-path=/ off` (plus `--yes` fallbacks) without touching any `/<slug>` project route, and surfaces the exact Tailscale error — including the one-time Linux `sudo tailscale set --operator=$USER` fix when `tailscaled` denies non-root edits.
- **Auto-integration of newly opened Chrome profiles**: the background auto-link watcher now checks the OS socket table (zero loopback TCP churn) to detect newly opened Chromium profile instances even when one Chrome slot is already connected, allows promptless `--remote-debugging-port` endpoints to attach across profiles even when another profile uses the unpacked extension (keeping prompted `DevToolsActivePort` blocked), and self-heals unmounted tabs in newly opened profiles after login/redirects via `autoBoot()` and the CDP verify tick.
- **No more premature `Auto OFF` on Gemini Web `Limit reached · Resets at HH:MM` before session wrap-up**: glued React/Base UI banner text (e.g. `01:03See usage`) and split inner spans no longer drop the reset time to `0s`, `gateRateLimit` now falls back to the live Gemini `5h` reset timestamp (`resetTime5h`) to stay in `Limit HH:MM` pause instead of turning `Auto OFF`, clearing the banner (e.g. switching models) triggers the one-shot wrap-up message instead of hitting `quota_exhausted`, and cached `jSf9Qc` usage reads no longer overwrite `updatedAtMs` so live 90%–97% wrap-ups fire promptly.

**Technical** :
- `rust/src/tunnel.rs`, `rust/src/ui.rs`, `rust/src/ui/actions.rs`: added `format_tailscale_root_remove_error()` and `remove_funnel_root_route_detailed()` (scoped `--set-path=/` fallback across `funnel`/`serve` + `--yes`, capturing stderr and surfacing the Linux operator hint), wired into `"nettoyer-route-racine"` with unit tests.
- `rust/src/aistudio.rs`, `extensions/aistudio-bridge/autocontinue.js`: added `should_watcher_attach_endpoint()`, `has_unattached_wanted_chromium_listener()`, and `active_cdp_pids()` in `ensure_auto_link_watcher()`; upgraded the CDP verify tick to require `__reboundAutoContinueMounted || __reboundAiStudioBridgeLoaded` once ready and invoke `ReboundAutoContinue.autoBoot()` when unmounted; fixed `autoBoot()` `!document.body` retry when `readyState !== 'loading'`.
- `extensions/aistudio-bridge/autocontinue.js`: normalized glued DOM `textContent` boundaries in `parseRateLimitBanner()`; upgraded Gemini & Claude `detectRateLimit()` to scan `findComposerZone()` + immediate siblings/parents, prefer `innerText`, and climb up to 2 ancestor containers instead of returning early on `waitSeconds === 0` leaf matches; exposed `resetTime5h` in `getLiveUsageQuotaSnapshot()` as a fallback in `gateRateLimit()`; added `state.rateLimitJustCleared` -> `rateLimitCleared` one-shot wrap-up on banner clearance; preserved cached `sampleUpdatedAtMs` in `applyGeminiUsageSample()` and tightened active `cacheTtlMs` to `6000ms`.
- `rust/src/aistudio/tests.rs`, `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `rust/Cargo.lock`, `extensions/aistudio-bridge/{manifest.json,manifest.firefox.json,content.js,autocontinue.js}`: bumped to `3.63.1` and added Rust + bridge regression tests `#111` & `#112`.

## [3.63.0] - 2026-12-26 -- Fix Linux WebKitGTK Local-URL Browser Spam, Firefox MV3 Extension & Standalone Tampermonkey Userscript

### Fixed

**Plain** :
- **Stopped external browser window spam on Linux launch**: on Linux (WebKitGTK), the native Studio window previously intercepted `<iframe>` loads (such as live Studio project previews on ephemeral `http://127.0.0.1:<port>/...` ports or local dev servers) as non-UI navigations and spawned an external browser window (`xdg-open`) on every load or refresh. Loopback HTTP/HTTPS frames (`127.0.0.1`, `localhost`, `[::1]`) now stay inside the native WebView (matching the UI CSP `frame-src`), only explicit external `http://`/`https://` links open in the system browser, and a short deduplication/burst guard prevents rapid duplicate browser spawns.

### Added

**Plain** :
- **Firefox / Zen / LibreWolf MV3 Extension (`aistudio-bridge-firefox`)**: rebound-mcp now automatically generates and keeps synchronized a dedicated Firefox MV3 extension folder (`<data-dir>/extension/aistudio-bridge-firefox/`) with Gecko `browser_specific_settings`, event-page `background.scripts` (`protocol.js` + `background.js`), no Chrome-only `contentSettings` permission, and live Firefox/LibreWolf/Waterfox/Zen detection — accessible in one click via **Integrate -> Browser Bridge -> Firefox extension**.
- **Standalone Tampermonkey / Violentmonkey Userscript (`rebound-mcp-bridge.user.js`)**: full browser bridge packaged as a single CSP/Trusted-Types-safe `.user.js` script (zero `eval()`, works permanently in Firefox, Zen, LibreWolf, Chrome, Brave, Edge, and Safari via `GM_xmlhttpRequest`) backed by a persistent least-privilege bridge token (`<data-dir>/ext-token`) and full `/api/ext/rpc` MCP support (`GET_STATE`, `EXECUTE_CALLS`, `BUILD_ONESHOT_PACK`, `LIST_PROJECT_FILES`, `GET_HANDOFF_SNAPSHOT`, `ACCOUNT_GUARD_*`, attachments). Install in 1 click, download, or copy directly from **Integrate -> Browser Bridge**.

**Technical** :
- `rust/src/native_ui.rs`: replaced naive prefix matching in `is_local_ui_url()` with parsed `url::Url` host/port checks (`is_loopback_host()`, `is_loopback_http_url()`, `is_http_or_https_url()`, `is_internal_webview_scheme()`), added `decide_navigation()` (`AllowInWebView` / `OpenExternally` / `DenySilently`), restricted `with_new_window_req_handler()` to `http`/`https` URLs, added `ExternalOpenGuard` (1.5 s per-URL dedup + 3 opens / 5 s burst cap) via `open_external_url_guarded()`, and added unit tests.
- `extensions/aistudio-bridge/manifest.firefox.json`, `extensions/aistudio-bridge/background.js`: added Firefox MV3 Gecko manifest, guarded `importScripts('protocol.js')` for Firefox event pages, added `Firefox`/`LibreWolf`/`Waterfox`/`Zen` detection in `detectExtensionBrowserName()`, and added safe `world` fallback in `execTypedTabScript()`.
- `rust/src/config.rs`, `rust/src/aistudio.rs`, `rust/src/aistudio/discovery.rs`, `rust/src/ui.rs`, `rust/src/ui/actions.rs`, `rust/src/ui/prefs_snippets.rs`: added persistent `load_or_create_ext_token()` (`ext-token`), `managed_firefox_extension_dir()` / `sync_unpacked_firefox_extension_to()` / `sync_unpacked_firefox_extension_dir()`, `build_tampermonkey_userscript()`, shared `ext_mcp_bridge` (`LocalMcpBridge`) + `BUILD_ONESHOT_PACK` in `handle_extension_rpc()`, `GET /api/userscript/rebound-mcp-bridge.user.js`, supported AI-site origin CORS check on `/api/ext/*` (still requiring valid `X-Ext-Token`), `aistudio-open-firefox-ext-dir` action, and `aiStudioFirefoxExtDir` / `userscriptPath` in `/api/snippets`.
- `interface/modules/integrate.js`, `interface/textes.json`, `rust/tests/repo_guards.rs`, `rust/src/aistudio/tests.rs`, `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `rust/Cargo.lock`, `extensions/aistudio-bridge/{manifest.json,manifest.firefox.json,content.js,autocontinue.js}`: wired Firefox & Tampermonkey UI controls with full FR/EN parity, bumped to `3.63.0`, and added Rust + bridge test `#110`.

## [3.62.0] - 2026-12-26 -- DeepThink 1-Shot Brain, Thought-Aware Local Execution & Zero-Reply Context Packs (No API Required)

### Added

**Plain** :
- **DeepThink 1-Shot Brain (`web_agent_sessions`)**: orchestrators can now consult DeepSeek, Qwen, Gemini Web, Claude.ai, or AI Studio in a single zero-follow-up turn using `one_shot: true` and `bundle_paths: [...]` (safely pre-bundling project files while enforcing jail and secret-file rules). `action='read'` now returns **both** the final reply (`lastReply`) and the model's full thinking/reasoning trace (`lastThought`, `thoughtChars`) across Extension and CDP transports, and the spawned worker is explicitly informed that Rebound reads its thinking trace and will send zero automated follow-up replies.
- **Thought-aware Local 1-Shot mode & `/pack` in the DeepSeek/Qwen vignette**: added a **`Local 1-Shot`** mode, a **`Pack 1-Shot`** button (`/pack [files]`), and an **`Apply Locally (0 reply)`** action on tool cards. Rebound pre-packs `plan_manage`, `git status`, `git diff`, and selected `@file` files into the composer for manual sending, explicitly tells DeepSeek/Qwen that Rebound's Thought-Bridge reads its DeepThink trace (so it can even place a `<rebound_call>` patch inside its thinking trace while keeping a clean human reply ending in `[REBOUND_DONE]`), and applies the action locally on disk with **zero automated replies** sent back to the chat.

**Technical** :
- `rust/src/web_agent_sessions.rs`, `rust/src/tools.rs`, `rust/src/mcp.rs`: added `one_shot`, `bundle_paths`, `include_thought` parameters, `build_bundle_context_block()` (backed by `resolve_browser_upload_paths`), `lastThought`/`thoughtChars`/`thoughtPreview` extraction in `js_inspect_tab_script()`, 1-Shot DeepThink worker banner & Thought-Bridge awareness in `prepare_spawn_worker_prompt()`/`arm_chat_agent_spawn_prompt()`, and unit tests.
- `extensions/aistudio-bridge/background.js`, `extensions/aistudio-bridge/chat-agent.js`, `extensions/aistudio-bridge/autocontinue.js`: added `BUILD_ONESHOT_PACK`, `lastThought`/`thoughtChars`/`thoughtPreview` in `EXT_READ_TAB`, `allowTerminalReply` option in `recoverCallsFromThought()`, `buildOneShotPackPrompt()`, `/pack` slash command, thought-aware `buildCompactPreamble({ mode: 'local_only' | ... })`, `local_only` (`Local 1-Shot`) mode, `Pack 1-Shot` button, and `Apply Locally (0 reply)` local execution path without composer reply.
- `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/{manifest.json,content.js,autocontinue.js}`: bumped to `3.62.0` and added bridge test `#109`.

## [3.61.0] - 2026-12-26 -- Reliable Multi-Agent Invocation, Auto-Continue Worker Awareness & Prompt Length Guardrails

### Fixed

**Plain** :
- **Spawned workers now know Auto-Continue will resume them automatically**: every agent spawned by `web_agent_sessions` (Gemini Web, Claude.ai, AI Studio, ChatGPT, DeepSeek, Qwen) and AI Studio Swarm now receives a compact autonomy banner stating whether Auto-Continue is ON (with turn budget) or OFF and instructing it not to emit `[REBOUND_DONE]`/`[REBOUND_ASK]` if it hits a per-turn tool-call cap. `autocontinue.js` also recognizes `"PARTIEL (plafond d'appels outils atteint)"` / tool-call cap messages as explicit continuation cues and blocks false completion detection on them.
- **Context-anchored follow-ups & single-shot amnesia recovery**: when `plan_manage` has no active step, Auto-Continue now extracts the remaining steps listed at the end of the assistant's previous message to anchor the continuation prompt instead of sending a blank generic nudge; if a model suddenly replies with context amnesia (`no prior context / active task ... [REBOUND_ASK]`) even though prior turns exist, Auto-Continue performs a single automatic recovery turn re-injecting the `@Rebound Mcp/<project>` connector, initial mission excerpt, and remaining steps before stopping on repeat.
- **Controlled prompt & continuation message lengths**: `web_agent_sessions` (`spawn` and `send`) now normalizes line breaks, warns past `6,000` chars, enforces a hard `16,000`-char ceiling (guiding callers to pass file paths instead of large pastes), and inserts prompts above `3,500` chars in chunks over CDP to prevent rich-editor freezes. Automated continuation prompts and footers in `autocontinue.js` were tightened to stay short and clean.
- **Verified, reliable invocation across both Extension and CDP transports**: brought the real-time browser extension transport up to full parity with CDP — adding `EXT_WAIT_READY` (SPA composer & controls hydration), model/effort selection + `autoContinue` live retry in `EXT_CONFIGURE_TAB`, `EXT_SEND_PROMPT` with Rebound-UI exclusion, text confirmation, disabled-Send wait, and post-submit verification (`submitVerified`), `EXT_READ_TAB` alignment (Qwen, DeepSeek, AI Studio, `accountRisk`, `autoContinue`), `check_spawn_parent_ambiguity` on extension spawns, and `chatgpt.com` tab support.
- **Honest submission status, fixed `accountRisk` inspection, and smarter Account Shield concurrency**: `spawn` and `send` now report `promptSubmitted` and fail closed (`ok: false` / error) whenever prompt submission is not verified (`submitVerified !== true`), `status`/`read` expose a unified `workerState` (`streaming`, `auto_continuing`, `partial_tool_limit`, `done`, `needs_user_input`, `account_risk`, etc.), `js_inspect_tab_script` defines `isOwnUi` (fixing silent `ReferenceError` that suppressed `accountRisk`), CDP composer focus clears stale drafts before insertion, and `active_on_surface` counts only spawned or streaming tabs so idle user tabs no longer block worker spawns.

**Technical** :
- `rust/src/web_agent_sessions.rs`: added `MAX_PROMPT_CHARS`/`SOFT_PROMPT_WARN_CHARS`/`CHUNK_INSERT_THRESHOLD_CHARS`, `validate_and_normalize_prompt()`, `prepare_spawn_worker_prompt()`, `classify_worker_state()`, chunked CDP `Input.insertText` with pre-clear & strict `submitVerified` failure, fixed `isOwnUi` in `js_inspect_tab_script()`, upgraded `try_execute_web_agent_sessions_via_extension()` (`check_spawn_parent_ambiguity`, `EXT_WAIT_READY`, full `EXT_CONFIGURE_TAB` model/effort/Auto-Continue, verified `EXT_SEND_PROMPT`, `EXT_READ_TAB` with `accountRisk` & `workerState`), scoped `active_on_surface` to spawned/streaming tabs, and added unit test `worker_autonomy_banner_prompt_bounds_and_worker_state_classification`.
- `extensions/aistudio-bridge/background.js`, `extensions/aistudio-bridge/autocontinue.js`, `extensions/aistudio-bridge/power.js`, `extensions/aistudio-bridge/protocol.js`, `rust/src/mcp.rs`, `rust/src/tools.rs`: added `EXT_WAIT_READY`, full `EXT_CONFIGURE_TAB`, verified `EXT_SEND_PROMPT`, unified `EXT_READ_TAB`/`EXT_PROBE_TAB`, `https://chatgpt.com/*` in `EXT_SUPPORTED_TAB_PATTERNS`, `"PARTIEL (plafond d'appels outils atteint)"` detection & anti-false-Done guard, `extractRemainingStepsSummary()` context-anchored continuations, `isContextAmnesiaReply()` + single-shot `buildContextRecoveryPrompt()` recovery in `autocontinue.js`, compacted continuation prompts/footers, and updated MCP/Swarm guidance.
- `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/{manifest.json,content.js,autocontinue.js}`: bumped to `3.61.0` and added bridge regression test `#108`.

## [3.60.0] - 2026-12-25 -- Account Shield (Anti-Ban Hard-Stop, Risk-Calibrated Pacing, Shared Account Guard & Vignette Health)

### Added

**Plain** :
- **Critical Account Risk Hard-Stop (Suspension / Policy Violation / CAPTCHA / Unusual Activity)**: Auto-Continue now detects account suspension and policy violation banners (FR/EN/ZH, including DeepSeek's dated suspension notice), Cloudflare Turnstile / CAPTCHA challenges, and unusual-activity warnings across DeepSeek, Qwen, Claude.ai, and Gemini Web. On detection, automation stops immediately with zero retries, raises a priority desktop notification, and locks the affected surface until the parsed unlock time (with a manual **Unlock** button in the vignette).
- **Risk-Calibrated Pacing & Non-Uniform Jitter per Platform**: replaced flat 4-second defaults with platform-specific Account Shield presets (**Cautious** / **Balanced** / **Free**). DeepSeek defaults to Balanced (`9s` minimum gap + payload reading-time delay up to `+5s`, bell-shaped `3-8s` jitter, `12 msg/10m` and `45 msg/60m` sliding budgets, `20-75s` polling backoff, and max `1` concurrent tab), with tailored profiles for Qwen, Claude.ai, and Gemini Web.
- **Conservative Escalation After Anti-Flood Warnings**: after a frequency-throttle notice, the adaptive gap decays slowly (only after `8` healthy turns instead of `2`), and a `2nd` anti-flood warning within `30 minutes` automatically switches the tab to **Safe mode (human click)** and alerts the user instead of retrying repeatedly. Thought-drift auto-interruption is disabled whenever account health is not `Green` and counts toward the shared budget.
- **Cross-Tab & Multi-Agent Shared Account Guard**: a persistent per-(surface, browser profile) guard (`account-guard.json`, with `chrome.storage.local` fallback when extension-only) coordinates action timestamps, sliding budgets, throttle history, and critical locks across all open tabs and `web_agent_sessions` workers (blocking `spawn`/`send` when locked, `RED`, or over the surface's concurrency limit).
- **Account Health Indicator in the Floating Vignette**: shows live account temperature (`GREEN` / `YELLOW` / `ORANGE` / `RED` / `LOCKED`), `10m`/`60m` counters, one-click `Cautious` / `Balanced` / `Free` preset switching, a quick **Go Safe** button on elevated load, and **Unlock** when locked.

**Technical** :
- `rust/src/aistudio/account_guard.rs`, `rust/src/aistudio.rs`, `rust/src/web_agent_sessions.rs`: added persistent `AccountGuardStore`, `handle_account_guard_rpc()` (`ACCOUNT_GUARD_CHECK`/`STATUS`/`RECORD`/`REPORT_RISK`/`UNLOCK` over both extension and CDP bridges), `check_account_guard_for_spawn_or_send()` and `record_global_account_action()` in `web_agent_sessions` (`spawn`/`send`), DOM `accountRisk` detection in `js_inspect_tab_script()`, and priority OS notification titles for critical risk events.
- `extensions/aistudio-bridge/autocontinue.js`, `extensions/aistudio-bridge/background.js`, `extensions/aistudio-bridge/chat-agent.js`: added `parseAccountLockUntilMs()`, `parseAccountRiskBanner()`, `detectAccountRiskInDoc()`, `ACCOUNT_SHIELD_PROFILES`, `getAccountShieldPolicy()`, `computeBellJitterSec()`, `evaluateAccountShieldBudget()`, upgraded `computeToolBridgePacingSec()`, guarded `maybeInterruptThoughtDrift()`, added vignette Account Shield UI & `chrome.storage.local` fallback in `background.js`, and strengthened `chat-agent.js` preamble/reminders to enforce aggressive `batch_read`/`batch` grouping.
- `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/{manifest.json,content.js,autocontinue.js}`: bumped to `3.60.0` and added Rust + bridge regression tests (`#107`).

## [3.59.1] - 2026-12-25 — Single-Owner CDP Guard, Zero-Popup `rebound-mcp cdp` Multiplexer, Agent-Browser Isolation & 98%–100% Quota Wrap-Up on Enable

### Fixed

**Plain** :
- **Stopped remote-debugging modal spam triggered by agent browser scripts**: scripts run through `execute_command` / `start_job` (for example Python/Node helpers opening direct WebSockets to Chrome/Brave/Edge `DevToolsActivePort` to drive Google AI Studio or web tabs) are now caught and blocked before opening a competing handshake — including 1-level local sibling imports and `sys.path` inline imports — guiding agents to use `web_agent_sessions`, `browser_upload`, or the new zero-popup `rebound-mcp cdp` CLI multiplexer (opt-out via `REBOUND_ALLOW_DIRECT_DEVTOOLS_CDP=1`).
- **Isolated third-party agent browsers from rebound-mcp CDP discovery**: expanded `is_third_party_automation_chromium_args()` to filter agent-launched Chromium profiles and flags (`.chrome-agent`, `chrome-agent`, `antigravity`, `ms-playwright`, `playwright-mcp`, `agent-browser`, `browser-use`, `cua-driver`, `chrome-devtools-mcp`, `mcp-chrome`, `--remote-debugging-pipe`, `--disable-blink-features=AutomationControlled`) so rebound-mcp never hijacks or interferes with browsers spawned by other agents.
- **Strict browser isolation in `web_agent_sessions` & `browser_upload`**: passing an explicit `browser` filter that matches no running CDP browser now fails closed instead of silently falling back to another open browser, and follow-up actions on tracked `web_agent_sessions` children reuse their recorded `cdp_port` directly without scanning unrelated browsers.
- **Deferred `--autoConnect` hybrid browser MCP servers**: `is_interactive_browser_mcp_server()` now also defers `--autoConnect` browser MCP configs on unfiltered `ext_search` calls.
- **Enabling Auto at 98%–100% quota now sends the wrap-up message instead of silently turning OFF**: clicking **ON** when a Gemini Web / Claude.ai session has already reached `98%`–`100%` 5h quota previously hit the `quota_exhausted` guard immediately and flipped Auto back to OFF without sending the session wrap-up prompt. Explicit enable (`justEnabled`) now sends the one-shot wrap-up prompt (locking `sessionWrapUpSent = true` so Auto stops cleanly after the wrap-up reply), while unattended loops at `>= 98%` still hard-stop to prevent model degradation.

### Added

**Plain** :
- **Zero-popup `rebound-mcp cdp` CLI multiplexer**: new `rebound-mcp cdp` subcommand (`--list-browsers`, `--list-targets`, `--target-id <id> --eval <js>`, `--method <CDP.method> [--params <json>]`, `--browser <name>`) that multiplexes raw CDP calls through `rebound-mcp ui`'s single already-approved bridge (`/api/aistudio/cdp-command`) without ever opening a new `DevToolsActivePort` WebSocket or triggering Chrome's "Allow remote debugging?" dialog.

**Technical** :
- `rust/src/security.rs`, `rust/src/tools.rs`: added `assert_command_respects_cdp_single_owner()` (inline + script + 1-level sibling/sys.path import inspection with `is_dev_or_test_command` and `REBOUND_ALLOW_DIRECT_DEVTOOLS_CDP=1` exemptions), wired into `execute_command` and `start_job`.
- `rust/src/aistudio.rs`, `rust/src/ui.rs`, `rust/src/main.rs`: added `AiStudioManager::list_connected_cdp_browsers()`, `resolve_connected_port()`, `run_cdp_cli()`, `Commands::Cdp`, and `listBrowsers` / `browser` routing on `/api/aistudio/cdp-command`.
- `rust/src/platform.rs`, `rust/src/mcp_hub.rs`, `rust/src/mcp.rs`, `rust/src/web_agent_sessions.rs`, `rust/src/browser_upload.rs`: expanded `is_third_party_automation_chromium_args()`, deferred `--autoconnect` in `is_interactive_browser_mcp_server()`, documented the Single-Owner CDP rule in `browser_agent_invocation_guidance()`, enforced fail-closed `browser` filtering in `web_agent_sessions` and `browser_upload`, and scoped tracked-child `web_agent_sessions` calls to `tracked_cdp_port`.
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: removed the premature `quotaEval.exhausted` hard-stop inside the `justEnabled && quotaEval.triggered && !sessionWrapUpSent` branch of `classifyTurnState()`, preserved `sessionWrapUpSent` on manual sends at `>= 98%`, and added regression test `#106`.
- `rust/src/security.rs`, `rust/src/aistudio/tests.rs`, `rust/src/mcp_hub.rs`, `rust/tests/cli_and_commands.rs`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `rust/Cargo.lock`, `extensions/aistudio-bridge/{manifest.json,content.js,autocontinue.js}`: bumped to `3.59.1` and added unit + CLI regression tests.

## [3.59.0] - 2026-12-25 — Studio: Faithful Replay, No Silent Gaps, Timeline Filter & Undo from Here

### Fixed

**Plain** :
- **Replay shows each step as it was**: an older step no longer displays the current version of a file; when its content is no longer kept, the timeline says so.
- **No silent gaps**: when more events happen than the server buffers, the Studio says how many were missed, and Studio Multi no longer drops all but the last 40 of a burst.

### Added

**Plain** :
- **Timeline filter** for writes or errors, and **Undo from here** to revert every file change made since a step.

**Technical** :
- `interface/scene-logique.js`: one read-event model for Solo and Multi, byte-budgeted timeline snapshots, step filtering and rewind selection.
- `rust/src/scene.rs`, `rust/src/server.rs`: `/api/scene` returns `perdus` when events left the buffer before being read.

## [3.58.4] - 2026-12-25 — DeepSeek & Qwen Thought-Bridge (Forgotten Call Recovery, Live Reasoning Probe, Speculative Prefetch, Drift Circuit-Breaker & Handoff Memory)

### Added

**Plain** :
- **Safe recovery of forgotten `<rebound_call>` blocks inside thoughts**: when DeepSeek (DeepThink) or Qwen drafts a valid `<rebound_call>` in its visible reasoning trace but forgets to copy it into its final reply, rebound-mcp now recovers the last drafted call automatically if it is strictly read-only (`read_file`, `batch_read`, `search_files`, `git_diff`, etc.) and asks for one-click approval (`Approve (from thought)`) for any write or side-effect tool. Final replies always take priority, and terminal `[REBOUND_DONE]`/`[REBOUND_ASK]` turns are never overridden.
- **Live reasoning probe & vignette progress**: the Live watchdog now tracks growth inside DeepSeek/Qwen thinking blocks so long reasoning phases never trigger false stuck-in-Live recoveries, while the floating vignette displays what the model is currently inspecting (e.g. `Thinking: read_file rust/src/mcp_hub.rs`).
- **Speculative read-only prefetch**: while the model is still thinking and emits a complete, strictly read-only `<rebound_call>` inside its reasoning block, rebound-mcp pre-executes the read in the background (with automatic invalidation on writes) so the tool result can be returned almost instantaneously once the reply finishes.
- **Live anti-drift circuit-breaker**: on armed chats with connected projects, if the model hallucinates `<rebound_results>`, enters a runaway `<rebound_call>` loop, or claims it cannot access local files inside its reasoning trace, Auto-Continue stops the derailed generation early and sends a concise corrective reminder.
- **Short reasoning memory on `/handoff`**: `/handoff` now distills ruled-out dead ends and key reasoning notes from the latest thought block into a compact bullet list so the fresh chat tab avoids repeating already-rejected paths.

**Technical** :
- `extensions/aistudio-bridge/chat-agent.js`: added `STRICT_READ_ONLY_TOOLS`, `isStrictReadOnlyCall()`, `recoverCallsFromThought()`, `summarizeLiveThoughtActivity()`, `extractSpeculativeReadCalls()`, `createSpeculativePrefetchCache()`, `detectThoughtDrift()`, `extractThoughtMemoryForHandoff()`, thought-memory section in `buildHandoffPrompt()`, and `· thought` / `(prefetched)` badges in `enhanceChatDom()`.
- `extensions/aistudio-bridge/autocontinue.js`: added `extractThoughtText()` and `extractActiveThoughtText()` to DeepSeek and Qwen adapters; extended `buildLiveDomProbe()` and `evaluateStuckLiveWatchdog()` with `thoughtLen`/`thoughtHash`/`thoughtSummary`; wired `maybeSpeculativePrefetchFromThought()`, `maybeInterruptThoughtDrift()`, prefetch consumption & write-invalidation in `runToolBridgeCalls()`, thought-call recovery with mandatory approval on writes in `actAfterSettle()`, and `thoughtMemory` in `runChatHandoff()`.
- `test-aistudio-bridge.js`, `publish.json`, `rust/Cargo.toml`, `rust/Cargo.lock`, `extensions/aistudio-bridge/{manifest.json,content.js,autocontinue.js}`: bumped to `3.58.4` and added test `#105`.

## [3.58.3] - 2026-12-25 — Integrations Polish & Bug Fixes (MCP Clients, Browser Bridge, Widgets, Servers & External MCP Hub)

### Fixed

**Plain** :
- **Browser bridge Disconnect & multi-surface support**: clicking the main Disconnect button with the target selector left on `Automatic` (`auto`) previously matched no browser and silently left the bridge connected; it now cleanly disconnects all linked browsers/extensions. Clicking the Google AI Studio card now opens via the active bridge (`chat` surface), attached tab badges accurately distinguish `AI Studio`, `Gemini Web`, `Claude.ai`, `DeepSeek`, and `Qwen`, quick shortcuts cover all five surfaces, and opening the extension folder always refreshes `bridge-local.json` first.
- **Local MCP snippets & updated Web AI clients**: Claude Desktop / Cursor / VS Code config snippets now fall back to the local `127.0.0.1` URL when no tunnel is active (matching CLI snippets and the local-usage hint). Ad-hoc running projects now appear in the Integrate project switcher and embed catalog alongside permanent projects, and Web AI cards are updated for Mistral Vibe, Grok (`grok.com/connectors`), Perplexity (*Plugins -> Remote MCP*), ChatGPT, plus Claude.ai / DeepSeek / Qwen bridge links.
- **Modular Widgets (`embed.js`) & Dashboards/Servers**: `ReboundEmbed.mount().setWidget()` now cleanly switches between single `widget` and multi-module `modules` modes while updating `origin`, `group`, styles, and `url`; isolated single widgets (`tree`, `terminal`, `preview`, `activity`, `changes`, `calls`) always force their target pane visible regardless of saved Studio toggles; generated `<rebound-widget>` / `<iframe>` attributes are HTML-escaped; `sauver-embed-config` now rejects invalid ports (`1..1023` / `>65535`) with a clear FR/EN error and immediately re-renders server templates with the effective host and port; and the watcher userscript covers all 6 supported AI sites.
- **External HTTP MCP session recovery**: Streamable HTTP servers in `mcp_hub` that restart and return `404`/`410` or expired-session errors now automatically reset their stale `Mcp-Session-Id`, re-initializing and retrying once for read-only discovery calls (`tools/list`, `resources/list`, `prompts/list`, `ping`) without ever auto-replaying `tools/call`.
- **Unstuck from "Live" state (browser vignette & extension SSE)**: added `evaluateStuckLiveWatchdog()` in `autocontinue.js` so the vignette automatically recovers instead of staying stuck on `Live` when a residual spinner/busy node persists without a Stop button (`>= 25s`), when a submitted user turn gets silently dropped without starting generation (`>= 35s`), or when `lastActedTurnEl` never receives a follow-up turn (`>= 20s`). DeepSeek/Qwen `isGenerating()` now ignores sidebar/navigation loaders and DeepSeek's `.ds-message` fallback excludes alert/empty nodes. On the Rust side, closed extension SSE streams (`tx.is_closed()`) immediately clear `streamConnected` instead of leaving the UI stuck on `Extension live`.

**Technical** :
- `rust/src/ui/actions.rs`, `rust/src/aistudio.rs`, `rust/src/ui/prefs_snippets.rs`, `rust/src/ui/backup_widgets.rs`, `rust/src/mcp_hub.rs`: handled `"auto"`/`"all"` in `aistudio-disconnect` & `disconnect_browser()`, synced `bridge-local.json` on `aistudio-open-ext-dir`, added `claude`/`deepseek`/`qwen` to `build_aistudio_surface_url()`, validated port bounds & `restartRequired` in `sauver-embed-config`, added local URL fallback for desktop JSON snippets, included live ad-hoc instances in `/api/snippets` and `/api/embed/catalog`, and added `is_http_session_expired_error()` + read-only re-init recovery in `ExternalMcpHub::call_upstream()`.
- `interface/modules/integrate.js`, `interface/embed.js`, `interface/app.js`, `interface/app.css`, `interface/textes.json`: added `classifyAttachedTab()`, `escHtmlAttr()`, fixed `parseMaxTurnsValue()` (`illimit\u00e9`), synced `integrerSelectedPort` with topbar selection & `snips.folder`, updated `WEB_AI_CLIENTS`/`WEB_AI_META`, fixed `ReboundEmbed.mount().setWidget()`, forced visible panes in `appliquerModeEmbedModulaire()`, refreshed server templates after saving config, and kept full FR/EN parity.
- `extensions/aistudio-bridge/autocontinue.js`, `rust/src/aistudio.rs`, `rust/src/aistudio/tests.rs`, `rust/src/mcp_hub.rs`, `rust/tests/ui_server.rs`, `test-aistudio-bridge.js`, `test-ui-browser.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/{manifest.json,content.js}`: added `evaluateStuckLiveWatchdog()`, DeepSeek/Qwen sidebar-loader & alert filters, `ExtensionClientState::has_live_stream()` (`!tx.is_closed()`), bumped to `3.58.3`, and added regression tests (`#104`, `integration_surfaces_and_disconnect_auto_or_all_clear_state`, `http_upstream_recovers_expired_session_on_readonly_list_without_replaying_tool_calls`, `ui_integrations_snippets_embed_validation_and_disconnect_auto`, `5c` in `test-ui-browser.js`).

## [3.58.2] - 2026-12-25 — Anti-Flood Throttle Recovery, Reliable Multi-Profile CDP Auto-Attach & Browser-Control Re-Prompt Fixes

### Fixed

**Plain** :
- **Automatic cooldown & recovery on anti-flood notices ("Messages trop frequentes. Veuillez reessayer plus tard.")**: added FR/EN/ZH frequency-throttle detection (`parseFrequencyThrottle`) across DeepSeek, Qwen, Claude.ai, and Gemini Web (including toasts, alerts, and inline notices beneath the user bubble). Instead of spamming retries or cutting off, Auto-Continue now cools down progressively (`25s -> 45s -> 90s -> 150s -> 240s`, honoring explicit wait hints), widens its adaptive minimum inter-send gap (`8s -> 12s -> 18s -> 25s`, decaying gently after healthy turns), and resumes cleanly even if an ephemeral toast fades out -- automatically re-sending the last `<rebound_results>` payload when a tool-bridge reply was rejected.
- **Preventive anti-flood pacing & polling backoff on DeepSeek/Qwen**: `runToolBridgeCalls` now enforces a minimum 4-second gap between consecutive `<rebound_results>` submissions (honoring user `minDelaySec`, jitter, hourly cap, and adaptive post-throttle gap) and automatically backs off (`10s -> 15s -> 25s -> 35s -> 45s`) when polling a still-running background job (`job_status`, `list_jobs`, `check_access_request`).
- **Stop repeated browser-control prompts**: hybrid external MCP configs combining a local `url` (e.g. `http://localhost:8931/mcp`) with `--extension` (Playwright MCP Bridge) are now deferred during broad unfiltered `ext_search` calls instead of triggering Chrome's extension approval tab; persistent CDP reconnection loops also filter out prompted `DevToolsActivePort` endpoints so a closed HTTP browser never switches silently onto your main Chrome/Brave profile; and the background watcher skips probing already-connected ports to eliminate loopback `TimeWait` socket churn.
- **Reliable automatic tab attachment when opening new Chrome profiles**: the active CDP bridge now runs a lightweight periodic `Target.getTargets` rescan (~4.8s) over the already-open WebSocket (zero new handshakes, zero popups) to catch tabs from newly opened profiles or lazy-restored sessions, injects immediately on `Runtime.executionContextCreated` instead of burning 0ms retries on `"Cannot find default execution context"`, cleans up destroyed targets and dead CDP sessions automatically, and switches injected scripts cleanly if a tab navigates between supported AI sites.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`: added `parseFrequencyThrottle()`, `computeToolBridgePacingSec()`, `POLLING_TOOL_NAMES`, progressive throttle cooldown & ephemeral-toast recovery (`waitedThrottleKey`, `freqThrottleStreak`, `adaptiveMinGapSec`, `lastToolResultPayload`), throttle-aware `findErrorScopedRetryButton()` & `hasPendingUnansweredUserTurn()` guards across all 4 adapters, and tool-bridge pacing/hourly-cap gating in `runToolBridgeCalls()`.
- `rust/src/aistudio.rs`, `rust/src/aistudio/discovery.rs`, `rust/src/mcp_hub.rs`: added `select_reconnect_cdp_endpoint()`, `is_cdp_session_dead_error()`, `is_cdp_missing_context_error()`, `discover_cdp_endpoints_excluding()`, `AiStudioManager::active_cdp_ports()`, periodic `Target.getTargets` rescan, `Runtime.executionContextCreated` and `Target.targetDestroyed` handling, dead-session eviction, cross-site script switching on `Target.targetInfoChanged`, and `--extension`-first detection in `is_interactive_browser_mcp_server()` even when `cfg.url` is set.
- `rust/src/aistudio/tests.rs`, `rust/src/mcp_hub.rs`, `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/manifest.json`, `extensions/aistudio-bridge/content.js`: bumped to `3.58.2` and added regression tests (`#103`, `reconnect_selection_refuses_devtools_active_port_and_classifies_cdp_errors`, `cdp_bridge_rescans_new_profile_tabs_and_recovers_missing_execution_context`, hybrid Playwright `--extension` + `url` deferral).

## [3.58.1] - 2026-12-24 — Fix Remaining Auto-Continue Cutoffs (Virtualized DOM Turn Identity, Flicker Guard & Verified Submits)

### Fixed

**Plain** :
- **Eliminate false `Auto-stopped: identical_response` cutoffs under DOM virtualization**: fixed a live DeepSeek/Gemini bug where virtualized message lists kept `lastIdx` constant across consecutive turns with identical text (such as repeated `job_status` polling calls), causing `turnKey` collisions in `seenToolTurnKeys` and `chatCallStatuses` that skipped tool execution and stopped Auto-Continue. Turn keys now bind to DOM element identity via `WeakMap` (`createTurnKeyResolver`), and `enhanceChatDom` no longer freezes `dataset.reboundRawText` on the actively streaming last turn.
- **Prevent self-stagnation on `isGenerating()` flickers**: `lastActedTurnEl` is no longer wiped as soon as `isGenerating()` briefly flashes `true` before a new model turn mounts; it now stays locked until a genuinely new DOM turn appears or the same turn's content hash changes (`isSameActedTurn`).
- **Reliable submissions & long-session stability**: DeepSeek, Qwen, and Claude `submitPrompt()` now verify actual submission (with synthetic Enter + CDP Enter fallback instead of returning `{ ok: true }` blindly), DeepSeek detects icon-only Stop squares inside the composer, `attach_and_send` retries twice on transient submit failures, `allowCount` resets per automated turn (default cap raised to `120`), and `isNewChatUrlTransition` covers `/a/chat` -> `/a/chat/s/...`, `/projects/...` -> `/chat/...`, and `/` -> `/app/...`.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`: added `createTurnKeyResolver()`, `markTurnActed()`, `clearActedTurn()`, `isSameActedTurn()`, DeepSeek composer icon-only Stop square detection, verified `submitPrompt()` on DeepSeek/Qwen/Claude, `Transient attach-submit retry`, per-turn `allowCount` reset (`maxAutoAllows: 120`), and extended `isNewChatUrlTransition()`.
- `extensions/aistudio-bridge/chat-agent.js`: accepted `ctx.getTurnKey` in `enhanceChatDom()` and skipped DOM card upgrade/raw-text freezing on the actively streaming last turn.
- `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/manifest.json`, `extensions/aistudio-bridge/content.js`: bumped to `3.58.1` and added regression test `#102`.

## [3.58.0] - 2026-12-24 — Semi-Automatic Safe Mode (Native Human Click), Jitter, Hourly Cap & Auto-Continue STOP Stability

### Added

**Plain** :
- **Safe mode (Native human click)** across Gemini Web, Claude.ai, DeepSeek, and Qwen: pre-fills the continuation draft directly in the site's composer without sending, highlights the real native Send button with a pulsing amber ring for a human click, pauses and highlights native `Allow`, `Continue`, `Confirm`, and `Retry` buttons instead of clicking them automatically, switches DeepSeek/Qwen tool calls to manual review while active, and sends desktop alerts via `NOTIFY_AGENT_ASK`.
- **Optional random jitter & hourly action cap**: added persisted **Random jitter max (s)** (0-60s extra random delay) and **Hourly action cap** (rolling 60-minute limit, `0` = unlimited) controls in the Auto-Continue drawer with live countdown and usage display.

### Fixed

**Plain** :
- **Prevent Auto-Continue STOP from cutting off unexpectedly**: fixed a live DeepSeek/Qwen bug where executing a `<rebound_call>` tool left the turn unmarked in `seenTurnKeys` and kept stale `lastProcessedRaw` after DOM tool-card upgrades, causing an immediate false `Auto-stopped: identical_response` cutoff on the next tick. Tool-result submits now retry twice on transient composer busy errors and reset text stagnation history after real tool execution.
- **Same-turn stagnation, media Stop false positives & URL drift guards**: tracked the last acted turn (`lastActedTurnEl` / `lastActedTurnCount`) across all 4 adapters so DOM mutations on an already-handled turn never trigger self-stagnation; filtered out voice/dictation/audio-playback/screen-share Stop buttons (`isNonGenerationStopLabel`) and React/Base UI turns in `findStopButton()`; scoped Gemini `detectErrorText()` outside conversation turns; and normalized `/u/0/` Gemini URLs and Qwen `/c/` / `/s/` new-chat transitions.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`: added `computeSafeJitterSec()`, `pruneHourlyActionLog()`, `checkHourlyCap()`, `resolveSafeModeAction()`, `insertDraftIntoComposer()`, `isNonGenerationStopLabel()`, Safe mode highlight styles (`data-rebound-safe-target="1"`), `lastActedTurnEl`/`lastActedTurnCount` guards, tool-bridge `seenTurnKeys` + transient submit retries, persisted Safe/jitter/hourly-cap settings, and drawer/pill controls.
- `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/manifest.json`, `extensions/aistudio-bridge/content.js`: bumped to `3.58.0` and added tests `#100` and `#101`.

## [3.57.0] - 2026-12-24 — DeepSeek/Qwen Full Auto (Accept All), Standalone Auto-Click "Continue", Cleaner Vignette Menu & Multi-Profile Extension Sync

### Added

**Plain** :
- **True Full Auto (Accept all) on DeepSeek & Qwen**: added a persisted **Accept all (incl. Web Search)** toggle and a one-click **Accept all** button on pending tool banners so users who explicitly want hands-free execution can run writes automatically even when DeepSeek's Web Search is active (while keeping the default Web Search write confirmation guard ON by default).
- **Standalone Auto-click "Continue" button**: added an independent, persisted **Auto-click "Continue" button** toggle that automatically clicks `Continue` / `Continuer` / `Continue generating` / `Keep generating` cutoff buttons on DeepSeek, Qwen, and Claude -- even when full Auto-Continue is OFF.
- **Cleaner, complete DeepSeek & Qwen vignette menu**: removed irrelevant or duplicate controls (`Auto-accept prompts`, quota wrap-up, duplicate project selector strip), brought **Max consecutive turns** to the main card, added persisted **Auto-retry errors (max)** for "Server is busy" hiccups, and persisted mode, budget, auto-arm, delay, and continue mode across reloads.

### Fixed

**Plain** :
- **Prevent accidental Retry on message #1 (Claude, Gemini, DeepSeek, Qwen)**: fixed a critical bug where enabling Auto-Continue scanned every visible `Retry` / `Regenerate` button on the page regardless of whether an error existed and clicked the first match (message #1), wiping the active thread view. `findRetryButton()` is now strictly scoped to retryable error containers (walking from the end) or the last model turn when an active retryable error is detected, and `classifyTurnState()` requires explicit retryable error text before emitting `click_retry`.
- **Extension sync & immediate SSE attach on new Chrome/Brave profiles**: `rebound-mcp` now also keeps any existing legacy `~/.easy-mcp/extension/aistudio-bridge` directory synchronized with updated assets and `bridge-local.json` when running from a portable/custom data directory, exposes `extensionDir` and `extensionBridgeReady` in `/api/aistudio/status`, stops caching failed `bridge-local.json` reads, and connects the SSE push stream immediately on `onInstalled`, `onStartup`, `GET_STATE`, and supported tab updates.

**Technical** :
- `rust/src/aistudio.rs`: extracted `collect_extension_sync_dirs()` (synchronizing managed dir, non-git sibling dir, existing legacy `~/.easy-mcp/extension/aistudio-bridge`, and dev checkout); exposed `extensionDir` and `extensionBridgeReady` in `status_json()`; supported explicit `allowWebWrites` + `modeOverride` on `EXECUTE_CALLS` without weakening the default Web Search confirmation guard.
- `extensions/aistudio-bridge/background.js`: added `allowWebWrites` setting + `EXECUTE_CALLS` override handling, avoided caching `null` results in `readLocalBridgeConfig()`, and triggered `connectLocalEventStream()` on `onInstalled`, `onStartup`, `GET_STATE`, and supported `tabs.onUpdated`.
- `extensions/aistudio-bridge/autocontinue.js`: added persisted DeepSeek/Qwen settings (`rebound_chat_mode_v1:*`, `rebound_chat_allow_web_writes_v1:*`, `rebound_chat_budget_v1:*`, `rebound_chat_auto_arm_v1:*`, `rebound_ac_autoclick_continue_v1:*`, `rebound_ac_max_turns_v1:*`, `rebound_ac_max_retries_v1:*`, `rebound_ac_min_delay_v1:*`, `rebound_ac_continue_mode_v1:*`), `tryStandaloneAutoClickContinue()`, `isRetryableErrorText()`, `findErrorScopedRetryButton()` (fixes message #1 Retry wipe across all 4 adapters), `supportsAllowPrompts: false` on DeepSeek/Qwen, expanded `findContinueButton()` labels/ARIA matching, and decluttered DeepSeek/Qwen drawer layout.
- `rust/src/aistudio/tests.rs`, `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/manifest.json`, `extensions/aistudio-bridge/content.js`: bumped to `3.57.0` and added Rust + JS tests (`#98`, `#99`).

## [3.56.0] - 2026-12-24 — Real-Time Extension Bridge (SSE Push, Zero Polling), Extension-First Multi-Agents & Uploads, Background Tick & Lexical Paste

### Added

**Plain** :
- **Real-time SSE extension push (< 5 ms)**: replaced the 30-second alarm polling bottleneck with a persistent loopback Server-Sent Events stream (`GET /api/ext/events` + `POST /api/ext/reply` + `POST /api/aistudio/ext-command`), delivering commands and background tab ticks instantly with zero approval popups and zero yellow automation banner.
- **Extension-first `web_agent_sessions` & `browser_upload`**: listing tabs, spawning child chats in the exact browser window/profile, configuring Auto-Continue, sending prompts, reading replies, closing spawned tabs, and uploading files (up to 16 MB via `DataTransfer` / `<input type="file">`) now run directly over the real-time browser extension when connected, falling back to CDP only when the extension is absent (or for explicit CDP ports / dynamic file-chooser triggers).
- **Unthrottled background Auto-Continue tick & CDP-free Lexical paste**: `autocontinue.js` and `content.js` subscribe to the service worker's `rebound-tab-tick` port so background tabs stay responsive without CDP, and Gemini React/Lexical composers use a Lexical-native `ClipboardEvent('paste')` path in Extension-only mode to avoid duplication.
- **Extension-first Integrate UX**: Step 1 now highlights the zero-popup real-time browser extension with a one-click **Open extension folder** button (`aistudio-open-ext-dir`), live **Extension live** badge, and CDP controls available as secondary fallback.

**Technical** :
- `rust/src/aistudio.rs`, `rust/src/aistudio/ws.rs`, `rust/src/ui.rs`, `rust/src/ui/actions.rs`: added `register_extension_stream()` / `touch_extension_stream()` / `unregister_extension_stream()` with `ExtStreamGuard`, `send_extension_command()` / `resolve_extension_reply()`, `has_live_extension_stream()`, `probe_ui_ext_clients()`, `send_ui_ext_command()`, `GET /api/ext/events`, `POST /api/ext/reply`, `POST /api/aistudio/ext-command`, and `aistudio-open-ext-dir`; exposed `base64_encode` as `pub(crate)`.
- `rust/src/browser_upload.rs`, `rust/src/web_agent_sessions.rs`: added `try_execute_browser_upload_via_extension()` and `try_execute_web_agent_sessions_via_extension()` ahead of CDP with strict `ext:<clientId>:<tabId>` routing and safe fallback rules.
- `extensions/aistudio-bridge/manifest.json`, `background.js`, `autocontinue.js`, `content.js`: bumped to `3.56.0`; added `tabs` permission and `chatgpt.com` / `colab.research.google.com` / `drive.google.com` host permissions; implemented `connectLocalEventStream()`, `broadcastExtensionTick()`, and CSP-safe typed command handlers (`EXT_LIST_TABS`, `EXT_OPEN_TAB`, `EXT_CLOSE_TAB`, `EXT_FOCUS_TAB`, `EXT_PROBE_TAB`, `EXT_CONFIGURE_TAB`, `EXT_SEND_PROMPT`, `EXT_READ_TAB`, `EXT_UPLOAD_FILES`); added `rebound-tab-tick` port listeners and `insertTextLexicalSafe()`.
- `interface/modules/integrate.js`, `interface/textes.json`: added one-click extension folder launcher and live extension transport badges with full FR/EN parity.
- `rust/src/aistudio/tests.rs`, `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`: bumped to `3.56.0` and added Rust + JS tests (`#97`).

## [3.55.0] - 2026-12-24 — Extension-First Tab & Vignette Bridge (Zero CDP Modal Loops) & Outside-Click Drawer Close

### Added

**Plain** :
- **Extension-first browser bridge (zero remote-debugging approval popups)**: the Chrome/Brave/Edge extension now connects directly to the local `rebound-mcp` UI over loopback using an ephemeral least-privilege extension token (`bridge-local.json`), auto-discovering active local MCP projects, reporting open AI tabs, opening tabs on demand, and relaying Auto-Continue ground truth, Ask notifications, media saves, and attachments without needing `DevToolsActivePort` CDP.
- **Vignette drawer closes on outside click or `Escape`**: clicking anywhere outside the floating vignette pill/drawer (or pressing `Escape`) now closes the menu immediately across Gemini Web, Claude, DeepSeek, Qwen, and Google AI Studio.

### Fixed

**Plain** :
- **Eliminated repeat "Allow remote debugging?" popups and phantom browser launches**:
  - `DevToolsActivePort` sessions no longer silently auto-reconnect after a WebSocket drop, neither startup persistence nor the background auto-link watcher ever initiates a `DevToolsActivePort` handshake automatically, and `rebound-mcp serve` refuses direct `DevToolsActivePort` WebSocket fallback even during a UI restart.
  - Broad `ext_search` calls no longer auto-spawn interactive browser MCP servers (such as `@playwright/mcp --extension` or `chrome-devtools-mcp`) that open a Chrome approval tab when no agent asked for them — they are now only started when targeted explicitly via `ext_search(server="...")` or `ext_call`.
  - Clicking **Connect** in **Integrate** no longer opens a blank AI Studio tab automatically (`autoOpen: false` by default), disconnecting an extension-linked browser clears it cleanly, and orphaned headless QA browsers are filtered out at discovery time.

**Technical** :
- `rust/src/aistudio.rs`, `rust/src/aistudio/ws.rs`, `rust/src/aistudio/discovery.rs`, `rust/src/platform.rs`, `rust/src/ui.rs`, `rust/src/ui/actions.rs`: added `should_auto_reconnect_cdp_slot()`, `should_background_attach_cdp_endpoint()`, and `should_refuse_direct_prompted_cdp()` hard guards; centralized third-party/QA Chromium filtering (`rebound-ui-qa`) inside `discover_cdp_endpoints()`; filtered `web_agent_sessions` and `browser_upload` endpoints by `browser` before connecting; defaulted `aistudio-connect` `autoOpen` to `false`; added `sync_extension_bridge_config()` / `clear_extension_bridge_config()` (`bridge-local.json` with dedicated ephemeral `ext_token`, gitignored and excluded from `web_accessible_resources`); added `handle_ui_extension_bridge()` (`POST /api/ext/heartbeat` and `POST /api/ext/rpc` enforcing `X-Ext-Token` + extension origin); wired live extension clients into `status_json()` (`transport: "extension"`), `open_surface_tab()`, and `disconnect_browser()`.
- `rust/src/mcp_hub.rs`: added `is_interactive_browser_mcp_server()` so unfiltered `search_tools()` never auto-spawns `--extension` / Playwright / Chrome DevTools stdio MCP servers that open browser approval tabs unless explicitly requested.
- `extensions/aistudio-bridge/background.js`, `autocontinue.js`, `content.js`, `interface/modules/integrate.js`: bumped to `3.55.0`; added MV3 alarm + debounced tab-event extension heartbeat, automatic local project sync, `OPEN_TAB`/`FOCUS_TAB`/`REINJECT` command execution, and local RPC forwarding; unified `autocontinue.js` transport so ground truth, Ask notifications, media extraction, and DOM attachments work without CDP; added capture-phase `pointerdown` (`ev.composedPath()`) and `Escape` outside-click drawer dismissal in both `autocontinue.js` and `content.js`.
- `rust/src/aistudio/tests.rs`, `rust/src/mcp_hub.rs`, `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/manifest.json`: bumped to `3.55.0` and added Rust + JS regression coverage (`#96`).

## [3.54.3] - 2026-12-23 — DeepSeek/Qwen Reasoning Anti-Confusion Bridge & Armed Auto-Continue Reminder

### Fixed

**Plain** :
- **DeepSeek / Qwen reasoning models stop looping in their thoughts instead of emitting `<rebound_call>`**: the armed preamble now states explicitly that `rebound-mcp` is a literal text bridge (not an internal/native function call or web-search tool) and must be written directly in the visible reply.
- **Auto-Continue reminders on armed chats**: when an armed DeepSeek/Qwen chat stops without emitting a tool call (e.g. promising to inspect files), Auto-Continue's follow-up now includes a compact reminder to output `<rebound_call>` literally in the visible reply.
- **Preserves `<rebound_call>` if rendered as a DOM element**: `extractTurnText` now restores literal `<rebound_call>...</rebound_call>` tags if a chat Markdown renderer parses them as unknown HTML elements instead of escaped text.

**Technical** :
- `extensions/aistudio-bridge/chat-agent.js`: clarified `buildCompactPreamble()` with explicit non-native text-bridge wording (`NOT a native/internal function call`, `never inside thoughts/reasoning, never via web search`).
- `extensions/aistudio-bridge/autocontinue.js`: bumped `AUTOCONTINUE_VERSION = '3.54.3'`, added `restoreDomReboundCallTags()` in turn extraction, and appended a compact `<rebound_call>` reminder in `buildContinuationPrompt()` when `config.toolBridgeArmed` is true (zero impact on native-MCP or unarmed tabs).
- `test-aistudio-bridge.js`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/manifest.json`: bumped to `3.54.3` and added `#95`.

## [3.54.2] - 2026-12-23 — Instant Auto-Continue STOP & DeepSeek/Qwen Code-Block JSON Parsing Fix

### Fixed

**Plain** :
- **Auto-Continue STOP and draft-pause brakes act immediately again**: clicking **STOP** (on the floating pill or in the drawer), **× Queue / Cancel queue**, or **Cancel / Keep draft** during the idle auto-send countdown no longer opens a confirmation prompt. Anti-misclick confirmations remain active (and opt-out) only on destructive or state-losing controls (**Reject**, **Reset counter**, **Ignore & continue**, and dashboard undo/stop/reset actions).
- **DeepSeek & Qwen `<rebound_call>` parsing no longer fails on code-block UI headers (`jsonCopier...` / `textCopier...`)**: DeepSeek's rendered code-block banner buttons (`json` / `text` + `Copy` / `Download` / localized equivalents) are now stripped during turn extraction and tolerated by the JSON parser, fixing `Malformed JSON inside <rebound_call>` errors on fenced tool calls.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `extensions/aistudio-bridge/manifest.json`, `publish.json`, `rust/Cargo.toml`: bumped to `3.54.2` (`AUTOCONTINUE_VERSION = '3.54.2'` for live CDP pill hot-upgrade); removed `requestUiConfirm()` from `stopBtn`, `bStop`, `unqBtn`, `bCancelQ`, `cancelCdBtn`, and `bKeepDraft`, updated the opt-out toggle label to `Confirm reject / reset / ignore-draft`, and stripped `.md-code-block-banner` / `.qwen-markdown-code-header` / `[class*="code-block-header"]` / non-payload `[role="button"]` in `deepseek.extractTurnText()` & `qwen.extractTurnText()`.
- `extensions/aistudio-bridge/protocol.js`, `extensions/aistudio-bridge/chat-agent.js`: added `extractBalancedJsonSlice()` fallback in `tryParseJsonLoose()` to strip code-block header/footer UI chrome before `{`/`[` and after matching `}`/`]` while keeping genuine malformed-JSON errors intact; trimmed project `Note (...)` preamble snippets cleanly on word boundaries.
- `test-aistudio-bridge.js`, `regressions.json`: updated `#94` to cover both instant `STOP`/draft-pause controls and DeepSeek/Qwen `jsonCopier`/`textCopier` `<rebound_call>` parsing.

## [3.54.1] - 2026-12-23 — Reliable Chromium Banner Auto-Hide & Stricter CDP Single-Owner Guards

### Fixed

**Plain** :
- **Auto-hiding Chromium's automated-control infobar now works reliably**: enabling **Hide Chromium remote-debugging banner** from **Settings** (not just **Integrate**) now dismisses existing infobars immediately, inspects each infobar individually (so sibling bars like `--no-sandbox` never block closing the right one), supports Brave containers and background click fallback, and keeps dismissing recreated banners silently when new tabs or windows open.
- **Stricter protection against Chrome remote-debugging prompt spam & loopback churn**: `rebound-mcp serve` never falls back to a competing direct `DevToolsActivePort` WebSocket when `rebound-mcp ui` is alive (even if a probe transiently times out), startup `connect_auto` no longer races the background watcher on the approval lock, and the watcher stops pinging already-connected browser ports every 12 seconds.

**Technical** :
- `rust/src/aistudio/windows_cdp.rs`: updated `build_windows_hide_banner_script_with_timeout` to descend through `InfoBarContainerView`/`BraveInfoBarContainerView` and match individual infobar nodes (`ConfirmInfoBarWithNormalLabel`, `ConfirmInfoBar`, `BraveConfirmInfoBar`, `InfoBarView`, `BraveInfoBarView`), added silent background `PostClick-Silent` fallback and expanded FR/EN banner phrases, and added `BANNER_DISMISS_IN_FLIGHT`/`BANNER_DISMISS_LAST_MS` + `spawn_cdp_banner_dismisser_throttled`.
- `rust/src/ui.rs`, `rust/src/aistudio.rs`: wired `state.aistudio.dismiss_remote_debugging_banners()` in `handle_ui_save_settings` when `aistudio.hideRemoteDebuggingBanner` is turned on, exposed `hideRemoteDebuggingBanner` inside `bridgeSettings` in `status_json`, triggered throttled dismissal on `Target.targetCreated`, startup, and watcher ticks, added `should_watcher_run_discovery` (skips `discover_cdp_endpoints` while all wanted browsers hold active slots), and split `update_prefs_inner(..., start_watcher: false)` inside `connect_auto`.
- `rust/src/aistudio/ws.rs`: set `ui_live = true` immediately when `load_live_ui_proxy_target()` succeeds (3 probe retries) so transient UI proxy timeouts still enforce the strict single-owner refusal on `DevToolsActivePort`.
- `rust/src/aistudio/tests.rs`, `regressions.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/manifest.json`: bumped to `3.54.1` and added unit tests (`hide_remote_debugging_banner_defaults_off_and_builds_safe_args_and_script`, `watcher_skips_discovery_when_all_wanted_browsers_active_and_throttles_backoff`).

## [3.54.0] - 2026-12-23 — Opt-Out Anti-Misclick Confirmations, Vignette Readiness, Banner Dismissal & Reliable Agent Spawn

### Added

**Plain** :
- **Anti-misclick confirmations across the dashboard and browser bridge (on by default, opt-out)**: undo, revert, overwrite, clear terminal/debug log, prune recordings, stop/restart project or sandbox, rotate key, stop background job, reset panes/layout/rules/order, switch/reset data folder, enable full session auto-approval, revoke/rotate read-only token, disconnect browser bridge, stop Swarm, and extension STOP / Reject / Reset counter / draft-cancel controls now ask for confirmation first. Critical security gates (leaving the project folder, unrestricted preset, factory reset) always require confirmation; everyday misclick prompts can be toggled off in **Settings → General & Alerts**, Studio **Display**, or the vignette **More settings** drawer.
- **Optional remote-debugging banner dismissal**: new opt-in `aistudio.hideRemoteDebuggingBanner` setting (off by default) passes quiet infobar flags to dedicated launched browser windows and, on Windows, silently dismisses only the Close button on Chromium's remote-debugging / automated-control infobar without disabling debugging.

### Fixed

**Plain** :
- **Agents wait properly when spawning new web tabs**: `web_agent_sessions` now waits for the page URL, composer, and model/effort controls to mount, retries model/effort selection while verifying the dropdown actually changed, holds the prompt safely if a requested model cannot be confirmed, waits for the Send button to enable after inserting text, and verifies submission.
- **Clear Bridge / Projects / Thread status in the floating vignette**: on DeepSeek and Qwen, the drawer now shows three separate indicators (**Bridge** health including extension-reload detection, **Projects** connection/sync status with error & timestamp, and **Thread** Armed / Auto-arm / Unarmed state) with secondary settings neatly tucked under **More settings**.
- **No more missed 1st-message arming on blank DeepSeek/Qwen chats**: sending a message before the initial sync finishes now waits for project connection and wraps the message cleanly (or sends unarmed with a clear log if no project is reachable).
- **Manual sends at 90–97% 5h quota preserve wrap-up**: manually sending a message while already above the wrap-up threshold no longer resets the session wrap-up lock into a continuation loop.

**Technical** :
- `rust/src/ui/prefs_snippets.rs`, `rust/src/ui/tests.rs`, `interface/index.html`, `interface/app.css`, `interface/app.js`, `interface/modules/integrate.js`, `interface/textes.json`: added `confirmDestructive` UI pref (default `true`), sticky `.bandeau-confirm` banner focusing Cancel first, `{ always: true }` retention on `skipJail` & `unrestricted`, toggles `#set-confirm-destructive` / `#ed-confirm-destructive`, and confirmation guards across Studio Undo, IDE revert/reload/overwrite, terminal/debug clear, recording prune, project/sandbox/job stop & restart, key rotation, data-dir apply/reset, layout/rules/order resets, `autoApproveRequests: "session"`, read-only token rotate/revoke, bridge disconnect, and Swarm stop.
- `extensions/aistudio-bridge/autocontinue.js`, `extensions/aistudio-bridge/chat-agent.js`, `extensions/aistudio-bridge/content.js`, `extensions/aistudio-bridge/manifest.json`, `publish.json`, `rust/Cargo.toml`: bumped to `3.54.0`; added `DEFAULT_CONFIG.confirmDestructive`, `requestUiConfirm`, drawer `.confirm-box` (`data-rebound-ui-confirm`), opt-out toggle (`data-rebound-confirm-toggle`), 2-click armed `Reject` on native tool-call DOM cards, `detectThreadArmedState`, `resolveBridgeReadiness`, `isExtInvalidatedError`, `shouldInterceptFirstMessageArm`, live `Sync` spinner/timestamp/error state, readiness strip (`data-rebound-readiness-strip`), collapsible `More settings`, pill status chips, and preserved `sessionWrapUpSent` on manual sends when 5h quota is in `[wrapThr, 98)`.
- `rust/src/aistudio.rs`, `rust/src/aistudio/prefs.rs`, `rust/src/aistudio/windows_cdp.rs`, `rust/src/aistudio/ws.rs`, `rust/src/aistudio/tests.rs`, `rust/src/ui.rs`, `reglages/donnees.ps1`: added opt-in `aistudio.hideRemoteDebuggingBanner` (default `false`), `build_dedicated_browser_args`, `build_windows_hide_banner_script_for_pid`, `spawn_cdp_banner_dismisser` on both bridge loop and `DevToolsActivePort` handshake success, and unit tests.
- `rust/src/web_agent_sessions.rs`: upgraded spawn readiness (`wait_for_tab_ready`), model/effort verification (`configure_tab_with_retries`, `modelGuardBlocked`), Qwen `textarea.message-input-textarea` submission & `js_verify_submitted_script` post-submit verification with retry, and unit test `spawn_pacing_waits_for_hydration_retries_model_picker_and_verifies_submit`.
- `test-ui-browser.js`, `test-aistudio-bridge.js`, `regressions.json`: updated multi/projects reset assertions for confirmation banner + cancel/confirm/opt-out verification, and added regressions `#93` and `#94`.

## [3.53.0] - 2026-12-23 — Shared Chat-to-Agent Engine (DeepSeek + Qwen), Floating Vignette & Updater Polish

### Added

**Plain** :
- **Shared Chat-to-Agent engine for DeepSeek & Qwen**: both `chat.deepseek.com` and `chat.qwen.ai` now share a full Chat-to-Agent bridge with automatic 1st-message arming (~600-token inline preamble filtered to your checked projects, collapsed to a 1-line badge in the user bubble), progressive tool discovery (`rebound_help`), native DOM tool cards with live status and direct **Approve & Run / Reject** buttons, and 1-line collapsible `<rebound_results>` pills.
- **128k context protection & `/handoff` relay**: adaptive 28 KB result budget (configurable 16/28/48/96 KB), per-chat file read cache/delta (skips resending unchanged files until edited), live context gauge in the floating pill, anti-drift micro-reminders, fuzzy `@file` autocomplete, `/plan` `/diff` `/git` `/handoff` `/tools` composer commands, and automatic image attachment when tools return media.
- **Qwen (`chat.qwen.ai`) multi-agent support**: Qwen is now supported in `web_agent_sessions` (Thinking toggle, model picker, answer extraction) with automatic compact protocol arming whenever a worker is spawned on DeepSeek or Qwen.

**Technical** :
- `extensions/aistudio-bridge/chat-agent.js`, `autocontinue.js`, `protocol.js`, `background.js`, `manifest.json`, `popup.html`, `publish.json`: added shared `ReboundChatAgent` module (`buildCompactPreamble`, `wrapFirstUserMessage`, `handleReboundHelpCall`, `createFileReadCache`, `estimateConversationContext`, `buildAntiDriftReminder`, `buildHandoffPrompt`, `fuzzyMatchFiles`, `extractAtQuery`, `extractSlashQuery`, `attachMediaFilesToComposer`, `enhanceChatDom`) and full `qwen` adapter (`chat.qwen.ai`, `textarea.message-input-textarea`, `.message-input-right-button-send`, `.response-message-content.phase-answer`, `.qwen-chat-thinking-status-card-title-text` stripping).
- `rust/src/aistudio.rs`, `rust/src/aistudio/formatting.rs`, `rust/src/web_agent_sessions.rs`, `rust/src/tools.rs`, `rust/src/mcp.rs`: added `CdpTargetKind::QwenWeb`, shared `build_cdp_chat_agent_script()`, adaptive `maxTotalChars` budget floor (4 KB), `LIST_PROJECT_FILES` and `GET_HANDOFF_SNAPSHOT` RPC handlers, `WebSurfaceKind::Qwen`, `arm_chat_agent_spawn_prompt()`, `qwen` enum in `web_agent_sessions`, and readable client label `"Qwen"`.

### Changed

**Plain** :
- **Redesigned browser floating vignette**: refreshed glassmorphism pill across AI Studio, Gemini Web, Claude.ai, DeepSeek, and Qwen — now draggable anywhere on screen (persisted per site, double-click grip to reset) and collapsible to a compact mini-badge via the `−` button so it never blocks chat controls.
- **More reliable in-app update UI**: fixed the invisible progress bar inside the topbar update popover, preserved the update-available indicator (`↑`) across language/config reloads, added a clean reload button if post-update reconnection times out, and cleared stale update errors on fresh checks.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `extensions/aistudio-bridge/content.js`: bumped to `3.53.0`; added frosted-glass styling, pointer drag persistence (`.pill-grip`), compact collapsed mode (`.pill-collapse-btn`), and live 128k context chip (`.ctx-chip`).
- `interface/index.html`, `interface/app.css`, `interface/app.js`, `rust/src/updater.rs`, `rust/src/ui/updates.rs`: fixed `#topbar-upd-pop` progress bar markup (`.upd-bar-track` / `.upd-bar-fill`), preserved `#brand-version.has-update` in `appliquerTextes()` and `chargerConfig()`, improved `attendreReconnexionApresUpdate()` recovery UI, bypassed incomplete cached ETags on forced checks, and reset inactive error progress on `POST /api/update/check`.
- `rust/src/aistudio/tests.rs`, `rust/src/web_agent_sessions.rs`, `rust/src/mcp.rs`, `test-aistudio-bridge.js`, `regressions.json`: added unit and bridge regression tests for Qwen CDP bundling, 28 KB adaptive budget, `arm_chat_agent_spawn_prompt()`, `ReboundChatAgent`, vignette controls, and updater fixes.

## [3.52.0] - 2026-12-23 — DeepSeek Web Support (`<rebound_call>`, Auto-Continue & Multi-Agents)

### Added

**Plain** :
- **DeepSeek (`chat.deepseek.com`) integration**: rebound-mcp now connects directly to DeepSeek Web tabs with Auto-Continue, `<rebound_call>` local tool execution (with automatic downgrade to Read Auto whenever DeepSeek web search is enabled), Ask/approval desktop notifications, and DeepSeek support inside `web_agent_sessions` (including DeepThink toggle mapping).
- **Reliable skill carryover across pooled client sessions**: loading a project skill once inside a multi-session client (such as Gemini Web rotating across concurrent MCP session IDs) now propagates cleanly to sibling active session transcripts so project write guards no longer reject subsequent edits.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `manifest.json`, `background.js`, `popup.html`, `content.js`: bumped to `3.52.0`; added `deepseek` site adapter (`chat.deepseek.com`, `/sign_in` guard, `/` -> `/a/chat/s/<id>` URL transition, `.ds-think-content` stripping, React native textarea value setter, `detectDeepSeekWebSearchActive()`), `<rebound_call>` tool-bridge execution loop with web-search safety downgrade and cockpit approval controls (`Full Auto` / `Read Auto` / `Manual` / `Inject Prompt`), and hot reinjection of `protocol.js` + `autocontinue.js`.
- `rust/src/aistudio.rs`, `rust/src/web_agent_sessions.rs`, `rust/src/tools.rs`, `rust/src/mcp.rs`: added `CdpTargetKind::DeepSeekWeb` with `build_cdp_deepseek_script()` (`shim + protocol.js + autocontinue.js`), `WebSurfaceKind::DeepSeek` (probe/inspect/DeepThink toggle/anti-toggle submit exclusion), `deepseek` enum in `web_agent_sessions`, and readable client label `"DeepSeek"`.
- `rust/src/hooks.rs`: propagated `RECENT_SKILL_ENTRIES` into existing non-empty sibling transcripts for the same `client_key` (unless `compact_boundary` is present).
- `rust/src/aistudio/tests.rs`, `rust/src/hooks.rs`, `rust/src/web_agent_sessions.rs`, `rust/src/mcp.rs`, `test-aistudio-bridge.js`, `regressions.json`: added unit and bridge regression tests covering DeepSeek CDP bundling, adapter/tool-bridge wiring, web-search guard, and pooled-session skill carryover.

## [3.51.0] - 2026-12-23 — Agent Ask-Mode Notifications, Voice Dictation Guard & Reorganized Settings

### Added

**Plain** :
- **Desktop notification when an agent enters Ask mode**: rebound-mcp now alerts you whenever an agent waits for your answer or approval (`[REBOUND_ASK]`, blocking questions, MCP approvals, or AI Studio manual/write approval). Fully toggleable in **Settings -> General & Alerts** and in the Studio display menu, with a built-in **Test notification** button.
- **Voice dictation & audio-mode awareness**: Auto-Continue and the AI Studio bridge now detect when you are speaking using a website's microphone/dictation mode (Gemini Web, Claude.ai, ChatGPT, Google AI Studio, or live speech-to-text streaming) and automatically wait instead of interrupting or overwriting your message.

**Technical** :
- `rust/src/ui/prefs_snippets.rs`, `rust/src/ui/tray_alerts.rs`, `rust/src/native_ui.rs`, `rust/src/ui.rs`: added configurable `notifOnAgentAsk` UI preference (default `true`, gated by master `notifSound`), `force` flag on `POST /api/notify` and `NativeUiCommand::NotifyAttention`, and localized Ask/approval notifications (`nat.rs.notif_ask_*`).
- `rust/src/aistudio.rs`, `rust/src/aistudio/prefs.rs`: added `NOTIFY_AGENT_ASK` CDP RPC handler (`handle_notify_agent_ask` with 60s deduplication and decoupled `set_ask_notifier` callback preserving server/UI layer isolation).
- `extensions/aistudio-bridge/autocontinue.js`, `extensions/aistudio-bridge/content.js`, `extensions/aistudio-bridge/background.js`: bumped to `3.51.0`; added `NOTIFY_AGENT_ASK` relay (`needs_user_input`, `[REBOUND_ASK]`, and AI Studio `pendingManual`), `detectActiveVoiceDictation()` + `isMicLaunchButton()` + live programmatic composer-mutation detection in `inspectComposerDraft()`/`resolveQueuedDraftAction()`/`classifyTurnState()`, and `isUserDictatingInAiStudio()` guard in `content.js`.

### Changed

**Plain** :
- **Cleaner, reorganized Settings page**: unified sticky scope & search header, grouped sidebar navigation with active category headers, a dedicated **Notifications & alerts** card in **General & Alerts**, **Comfort & confirmations** moved alongside Security controls, card-style toggle switches with danger highlights, and **Advanced** badges for clarity.

**Technical** :
- `interface/index.html`, `interface/app.js`, `interface/app.css`, `interface/textes.json`: merged scope banner and settings toolbar, added `#reglages-cat-head`, `#carte-notifications` (`#set-notif-sound`, `#set-notif-ask`, `#set-idle-alert-min`, `#btn-test-notif`), `#set-reduced-motion`, Studio `#ed-notif-ask` bi-directional sync, `.ligne-toggle` styling for boolean fields, `.ligne-danger.actif` highlighting, and full FR/EN i18n parity.
- `rust/src/ui/tests.rs`, `rust/src/aistudio/tests.rs`, `test-aistudio-bridge.js`, `test-ui-browser.js`: added unit, bridge, and real-browser regression tests covering Ask notifications, dictation detection, and reorganized Settings UI.

## [3.50.3] - 2026-12-22 — Hardened Multi-Browser Session Isolation, Compact External Schemas & Workspace Health Summary

### Fixed

**Plain** :
- **Zero accidental writes to user tabs or other browsers**: `send` and `configure` on `web_agent_sessions` target spawned child sessions by default, refusing untracked user tabs unless `force=true` is explicitly passed.
- **No cross-browser parent guessing or focus pollution**: read/probe actions stop enabling focus emulation on every tab, scan Chrome and Brave fairly, ignore AI Studio *Stop sequences* buttons, and refuse ambiguous cross-browser spawns.

**Technical** :
- `rust/src/web_agent_sessions.rs`: added `verify_write_target_allowed` (tracked `SpawnedChild` ownership + `cdp_port`/`browserContextId` check on `send`/`configure`, `force=true` opt-in for untracked tabs) and `check_spawn_parent_ambiguity` (fail-closed cross-browser spawn guard requiring a unique `mentions_project` winner with margin >= 25 when `parent_target_id`/`browser`/`browser_context_id` are omitted); skipped `Emulation.setFocusEmulationEnabled(true)` on read-only probes in `attach_tab(..., emulate_focus)`; switched `probe_web_tabs` to round-robin across browsers (cap 24), expanded `mentionsProject` to first 2 + last 4 turns, and narrowed `isStopBtn` to exclude AI Studio *Stop sequences* buttons.
- `rust/src/web_agent_sessions.rs`, `regressions.json`: added unit regression test `write_target_guard_and_cross_browser_spawn_disambiguation`.

### Added

**Plain** :
- **Compact external MCP schemas**: `ext_search(include_schema=true)` trims verbose nested schema descriptions and metadata so large external servers no longer flood agent context.
- **Workspace health & access summary**: `get_current_project` now reports shell, jail, auto-approve mode, task counts, session-approved grants, and pending UI approval requests in one call.

**Technical** :
- `rust/src/mcp_hub.rs`: added `compact_tool_schema` + `prune_schema_value` in `search_tools` when `include_schema=true` (adaptive char budget 2400 filtered / 480 wide / 1200 default while preserving types, `required`, enums, and property names) + unit test `compact_tool_schema_trims_verbose_descriptions_and_preserves_structure`.
- `rust/src/tools.rs`, `rust/tests/mcp_security_git.rs`: extended `get_current_project` with `Workspace health:` and `Access:` summary lines, updated `web_agent_sessions` `force` description, and added E2E assertions.

## [3.50.2] - 2026-12-22 — Background-First Chrome Modal Auto-Approval & Startup Lock Fix

### Fixed

**Plain** :
- **Chrome remote-debugging prompt validates reliably in the background**: approval now clicks the real modal dialog in the background without stealing focus or stalling on minimized windows.
- **No startup timeout race between Brave and Chrome**: multi-browser auto-connect now finishes cleanly without cutting Chrome's approval short behind Brave, and stops unnecessary 4-second port probes during backoff.

**Technical** :
- `rust/src/aistudio/windows_cdp.rs`: rewrote the Windows UIA CDP modal auto-approver to resolve the actual child modal HWND (`Get-ModalHwnd`) instead of targeting Chrome's disabled parent window (`IsEnabled=False`), perform background-first `InvokePattern.Invoke()` on attempt 1 (lazy `Ensure-Win32` compilation, zero focus steal on background/occluded windows, `ShowWindow(SW_RESTORE)` only when minimized/offscreen), fall back to `PostClick-Button` (`PostMessage` `WM_LBUTTONDOWN`/`WM_LBUTTONUP` on `$dlgHwnd`) on attempt 2, focus `$dlgHwnd` only from attempt 3+, fix PowerShell `$script:` scoping on `prevFg`/`restoredHwnd`/`wasIconic`, raise the approver deadline to `20s`, and log real `stderr` errors on timeout/failure.
- `rust/src/aistudio.rs`, `rust/src/aistudio/ws.rs`: started `ensure_auto_link_watcher()` only after the initial `connect_auto()` pass completes in `start_persistent_background()`, recorded `connect_auto()` prompted failures in `failed_backoff` (24h per PID), throttled background discovery ticks to 12s while backoff is active, raised outer `ready_timeout` for `DevToolsActivePort` to `55s` with a dedicated `24s` per-browser handshake timeout inside `cdp_approval_lock()`.
- `rust/src/aistudio/tests.rs`, `regressions.json`: extended `cdp_prompt_spam_guards_and_approver_focus_activation_fix` and verified live against isolated Chrome 148 across foreground, background, minimized, and occluded scenarios (`4/4` `HTTP/1.1 101` on `tries=1`).

## [3.50.1] - 2026-12-22 — Prevent Auto-Continue Turning Off & Stop Chrome Remote-Debugging Prompt Spam

### Fixed

**Plain** :
- **Auto-Continue stays ON mid-session**: an older browser extension or a bridge reload can no longer reset an active tab back to OFF, and live settings carry over automatically.
- **No false stops during waits or new chats**: repeated wait turns no longer stop for repetition, starting a new chat on Claude or ChatGPT stays active, and brief send hiccups retry before stopping.
- **No more stuck or repeated Chrome remote-debugging prompts**: background tools stop opening duplicate browser connections, third-party automation browsers are ignored automatically, and auto-approval now wakes minimized Chrome windows reliably.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`: bumped `AUTOCONTINUE_VERSION` to `3.50.1`; added `compareSemver`, `shouldYieldAutoContinueMount` (blocks non-CDP displacement of CDP instances and prevents older/equal versions from remounting over active tabs), and `extractCarryoverAutoState` (restores `enabled`, `maxConsecutive`, `autoAllow`, `continueMode`, `promptPreset`, `minDelaySec`, `consecutiveCount`, `sessionWrapUpSent`, and `boundConversationUrl` on legitimate upgrades/reinjections within the same conversation); extended `isNewChatUrlTransition` to Claude.ai (`/new` -> `/chat/<id>`) and ChatGPT (`/` -> `/c/<id>`); exempted `[REBOUND_WAIT:...]`, `mcpBusyEscalated`, and async-wait turns from `detectStagnation` in `classifyTurnState`; added transient `submitPrompt` retry (`consecutiveSubmitFails`, up to 2 retries before `stopNow`).
- `extensions/aistudio-bridge/content.js`: bumped `BRIDGE_VERSION` to `3.50.1`; replaced strict version equality in mount guard with semver `>=` check (`compareBridgeSemver`) and preserved `tabAutoModeOverride`/`tabMaxTurnsOverride` across bridge upgrades.
- `rust/src/aistudio/windows_cdp.rs`: fixed Windows CDP modal auto-approver hang/failure — added `IsIconic`/`ShowWindow(SW_RESTORE)` for minimized browser windows, `AttachThreadInput` + `SwitchToThisWindow` + `BringWindowToTop` to bypass Windows background foreground lock, 560ms wait past Chromium's `InputEventActivationProtector`, and removed per-attempt `$prevFg` focus ping-pong (restoring previous foreground window only after modal dismissal or in `finally`).
- `rust/src/aistudio/ws.rs`, `rust/src/aistudio.rs`, `rust/src/aistudio/discovery.rs`, `rust/src/platform.rs`: enforced strict single-owner rule (`should_refuse_direct_prompted_cdp_when_ui_live`) so `rebound-mcp serve` never opens competing direct `DevToolsActivePort` WebSockets when `rebound-mcp ui` is live; added 10-min standalone prompted cooldown, 24h per-PID watcher circuit breaker (`watcher_failure_backoff_secs`) on prompted failures/timeouts, `http:<port>` classification when `/json/version` matches `DevToolsActivePort`, and third-party automation Chromium filtering (`is_third_party_automation_chromium_args` / `_pid`).
- `test-aistudio-bridge.js`, `rust/src/aistudio/tests.rs`, `regressions.json`: added regression tests (#89 JS + `cdp_prompt_spam_guards_and_approver_focus_activation_fix` Rust).

## [3.50.0] - 2026-12-22 — Strict Multi-Browser/Profile Targeting & Autonomous Child-Session Controls

### Added

**Plain** :
- **Zero wrong-browser or wrong-tab file uploads**: background uploads now scan all open browsers and profiles, list available tabs first, and refuse to guess when two tabs share the same site.
- **Autonomous child sessions with turn budgets and effort control**: spawned sibling chats can now turn Auto-Continue on or off, set a turn limit, choose a coding or general style, and pick low to maximum reasoning effort.
- **Stricter window and tab isolation**: background browser and window tools now refuse ambiguous matches when several tabs or windows match, and generic chat titles can no longer steal another session's pending files.
- **Instant wrap-up above 90% when turning Auto ON**: enabling Auto-Continue above 90% quota now sends the wrap-up message immediately and asks for a short, simple next-session prompt mentioning the MCP.

**Technical** :
- `rust/src/browser_upload.rs`, `rust/src/tools.rs`: added multi-browser CDP scanning (`connect_all_upload_endpoints`), read-only `action="list_tabs"` (permitted in read-only mode), exact filtering by `target_id`, `browser`, `browser_context_id`, and `account_prefix`, DOM identity probing (`accountLabel`, `visible`, `hasFocus`), and strict fail-closed `select_matching_tab_strict` refusing any `matches.len() > 1` match; upgraded static `<input type="file">` deep query to skip `webkitdirectory` and `capture` inputs.
- `extensions/aistudio-bridge/autocontinue.js`, `extensions/aistudio-bridge/content.js`, `rust/src/aistudio.rs`: bumped `AUTOCONTINUE_VERSION` and `BRIDGE_VERSION` to `3.50.0`; added cross-world external control channel (`dataset.reboundAcPendingConfig`, `rebound-autocontinue-configure`, `dataset.reboundAcState`, `window.__reboundAutoContinueControl`, `normalizeExternalAutoConfig`) supporting `auto_continue`, `max_turns`, `auto_allow`, `continue_mode`, `prompt_preset` (protected from async profile overwrite), and `min_delay_sec` on Gemini Web, Claude.ai, and Google AI Studio; tightened `resolveScopedGroundTruth` single-session `pendingAttachments` isolation against generic tab titles; added explicit `port` routing to `CDP_ATTACH_FILES`.
- `rust/src/web_agent_sessions.rs`, `rust/src/virtual_mouse.rs`: added `AutoContinueConfig` (`parse_auto_continue_config`, `js_configure_auto_continue_script`), smart `resolve_require_max_effort` (`true` for `high`/`max`/`xhigh`, `false` for `medium`/`low`), exact Gemini Web `high` vs `max`/`xhigh` effort cycling and Claude Web Extended Thinking disable support, `autoContinue` live telemetry in `status`/`read`/`list`, `browser` filter, strict `select_tab_index_with_policy(..., strict_unique=true)` on `configure`/`send`/`status`/`read` plus decisive-margin guard on multi-profile `spawn`, and fail-closed `virtual_mouse::win_impl::select_unique_window`.
- `extensions/aistudio-bridge/autocontinue.js`, `extensions/aistudio-bridge/content.js`, `extensions/aistudio-bridge/protocol.js`: added `justEnabled` immediate >=90% wrap-up trigger on Auto activation (Gemini Web, Claude.ai, and AI Studio `maybeSendImmediateQuotaWrapUpOnAutoEnable`) and updated wrap-up prompts/notices to request a short, simple copy-paste next-session prompt explicitly mentioning the active MCP connector.
- `rust/src/mcp.rs`, `rust/src/tools.rs`, `extensions/aistudio-bridge/protocol.js`, `LLM-GUIDE.md`, `test-aistudio-bridge.js`, `regressions.json`: updated multi-agent and strict-targeting instructions and added Rust + JS (#87, #88) regression tests.

## [3.49.5] - 2026-12-21 — Studio Shows Images and Job Output

### Fixed

**Plain** :
- **Images now appear in the Studio** (editor, preview panel and Multi tiles) instead of "binary file"; the dashboard server refused them before.

### Added

**Plain** :
- **Output of long background commands shows in the Studio terminal** when the agent checks on them, instead of staying invisible.

**Technical** :
- `interface/app.js`: `imageStudio()` fetches `/api/scene-raw` with the `X-Token` header and displays a blob URL (an `<img src>` cannot send the token: 401); reveal sweep in `interface/app.css`.
- `rust/src/tools.rs`: `job_status` / `interact_job` emit a `cmd` scene event when they carry new output or an exit code (`job_poll_has_news`, `parse_job_exit`), never for empty polls.
- `test-ui-browser.js` (6b3) and a unit test cover both.

## [3.49.4] - 2026-12-21 — Same-Profile Child Web Agent Sessions, Gemini Web DOM Fixes & Multi-Agent Workflow Guidance

### Fixed

**Plain** :
- **Child AI chats always open in your active Chrome profile**: parallel delegated tabs now open in the exact same Chrome profile and window instead of jumping to an unrelated default profile.
- **Reliable Gemini Web reading, sending, and effort detection**: fixed model/effort parsing (no more false `more_vert` or refresh icons blocking sends), message reading, and composer readiness waiting.
- **Clearer multi-agent delegation instructions**: agents now follow a clear detect, spawn, wait/read, and close workflow in the same Chrome profile, and avoid launching Playwright for sibling AI chats.

**Technical** :
- `rust/src/web_agent_sessions.rs`: added `WebSessionContext` and multi-browser CDP scanning across all active Chromium endpoints; added caller tab scoring (`score_parent_tab_candidate`, `select_best_tab_index`) using project slug/name, active streaming state, session title, and visibility; replaced bare `Target.createTarget` with in-page background Ctrl/Cmd+Click `<a target="_blank" rel="noopener noreferrer">` from the parent tab plus strict `browserContextId` verification (`verify_spawned_profile`) that automatically closes any stray cross-profile tab; added `parent_target_id` and `browser_context_id` inputs; added dynamic composer readiness polling (`wait_for_composer_ready`) and repaired Gemini Web DOM selectors (`.gm-effort-badge`, `[data-test-id="bard-mode-menu-button"]`, `model-response > message-content`, junk UI icon filtering via `is_junk_ui_token`).
- `rust/src/aistudio/ws.rs`, `rust/src/ui/security_http.rs`: fixed single-owner UI CDP proxy authentication header (`X-Token` with backward-compatible `x-easy-mcp-token` acceptance) so `web_agent_sessions` and `browser_upload` reuse the UI-owned CDP WebSocket cleanly.
- `rust/src/mcp.rs`, `rust/src/tools.rs`, `rust/src/hooks.rs`, `extensions/aistudio-bridge/protocol.js`: passed session/project context to `web_agent_sessions`, upgraded tool schema and system/session guidance with the exact parallel delegation workflow and explicit warning against external browser MCPs for sibling AI chats.
- `rust/src/web_agent_sessions.rs`, `test-aistudio-bridge.js`, `regressions.json`: added unit and mock bi-profile CDP tests (`verify_spawned_profile_blocks_cross_profile_tab`, `parent_tab_scoring_prefers_caller_profile_over_unrelated_default_profile`, `spawn_in_parent_profile_preserves_context_and_aborts_on_mismatch`) and JS guidance assertions.

## [3.49.3] - 2026-12-21 — Single-Owner CDP Reuse, Multi-Instance Discovery, Strict Protocol Tag Parsing & Auto Continuation Merging

### Fixed

**Plain** :
- **Fewer remote-debugging approval popups and multi-instance browser support**: `browser_upload` and `web_agent_sessions` now reuse the active bridge connection instead of opening new WebSockets, and multi-instance / custom-profile Chrome and Brave windows are discovered and verified automatically.
- **No more false Ask / Done / Wait pauses**: mentioning `[REBOUND_ASK]`, `[REBOUND_DONE]`, `[REBOUND_WAIT:...]` or terms like `API key` in prose, tables, or explanations no longer stops Auto-Continue prematurely.
- **Seamless user messages while Auto-Continue is ON**: queued drafts, idle auto-sent drafts, and manual messages sent with Auto enabled automatically include the continuation / Auto-Continue protocol instruction so the assistant keeps going without a second nudge.

**Technical** :
- `rust/src/platform.rs`, `rust/src/aistudio/discovery.rs`: added `--user-data-dir` process command-line parsing (`parse_user_data_dir_from_args`, `discover_chromium_custom_user_data_dirs`), live loopback Chromium listener scanning (`chromium_loopback_listeners`), and stale `DevToolsActivePort` owner validation (`process_name_for_pid`, `process_name_matches_expected_browser`).
- `rust/src/aistudio/windows_cdp.rs`, `rust/src/aistudio.rs`, `rust/src/aistudio/ws.rs`, `rust/src/ui.rs`, `rust/src/browser_upload.rs`, `rust/src/web_agent_sessions.rs`: added serialized prompted-handshake approval (`cdp_approval_lock`) with PID-targeted UIA approval and `IsEnabled` check (`build_windows_cdp_approver_script_for_pid`); added single-owner CDP reuse (`CdpSessionClient` routing through authenticated loopback `POST /api/aistudio/cdp-command` / `CdpControlCmd::SendRaw` with `waitForEvent` capture and liveness-checked process-local WS pooling); added periodic multi-instance discovery rescanning, slot-collision avoidance on reconnect, and post-injection verification (`verifiedTabs`) with throttled self-healing re-injection on `bg_tick`.
- `extensions/aistudio-bridge/autocontinue.js`: bumped `AUTOCONTINUE_VERSION` to `3.49.3`; unified strict terminal protocol tag matching in `findLiveProtocolTagMatch()` (rejecting prose meta-mentions, parenthetical explanations, Markdown tables, and non-terminal occurrences across `[REBOUND_DONE]`, `[REBOUND_ASK]`, `[REBOUND_CONTINUE]`, and `[REBOUND_WAIT:Ns]`); narrowed `hasBlockingUserQuestion()` to require explicit user-directed credential requests; added `mergeUserMessageWithContinuation()` wired into `sendExistingUserDraft()`, `onDocKeydown()`, and `onDocClick()` (with `manualMergeBypassSig` fail-safe and rich mention-chip protection).
- `rust/src/aistudio/tests.rs`, `test-aistudio-bridge.js`, `regressions.json`: added Rust unit tests (`multi_instance_user_data_dir_parsing_and_stale_owner_validation`, `cdp_bridge_single_owner_raw_proxy_and_injection_verifier_self_heal`) and JS regression suite #86.

## [3.49.2] - 2026-12-21 — One Motion Policy for Studio

### Changed

**Plain** :
- **Reduced motion follows your system setting right away**, without reloading the dashboard.
- **The live Studio keeps animating when its window is visible but not focused** (second screen); animations pause when the page is hidden.

**Technical** :
- `interface/app.js`, `interface/scene-logique.js`: one animation policy shared by Solo and Multi (`peutAnimer`, `dureeCurseur`, `SEUILS_RATTRAPAGE`); layout reads grouped before writes in agent cursor moves; live `prefers-reduced-motion` listener.
- `interface/app.css`: single motion policy for hidden / unfocused / reduced states, `--ease-pop` token, unused keyframes removed; `interface/index.html`: quieter screen-reader announcements for terminal and Multi grid.
- `test-scene.js`, `test-ui-browser.js`: policy unit tests and a live reduced-motion browser check.

## [3.49.1] - 2026-12-21 — Respect Explicit [REBOUND_WAIT:Ns] Over mcp_busy_wait Backoff

### Fixed

**Plain** :
- **Explicit wait durations stay exact during background jobs**: when an assistant ends with `[REBOUND_WAIT:30s]` while a job is running, Auto-Continue waits that exact duration instead of stretching it with backoff.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`: bumped `AUTOCONTINUE_VERSION` to `3.49.1`; guarded the `mcpBusyEscalated` delay override in `classifyTurnState()` (`withDelay`) with `(!asyncCue || asyncCue.source !== 'protocol_tag')` so explicit `[REBOUND_WAIT:Ns]` / `[REBOUND_WAIT:Nm]` tags take precedence over `mcp_busy_wait` progressive backoff while preserving user-configured `minDelaySec` and keeping `mcp_busy_wait` backoff for untagged turns.
- `test-aistudio-bridge.js`, `regressions.json`: added regression assertions confirming `[REBOUND_WAIT:30s]` and `[REBOUND_WAIT:5s]` override `mcp_busy_wait` at `asyncWaitStreak = 4` while `minDelaySec` still applies.

## [3.49.0] - 2026-12-20 — Browser-Rights Multi-Agent Invocation Guidance

### Added

**Plain** :
- **Browser-rights multi-agent hint**: when an agent can interact with browsers (writable mode), rebound-mcp tells it it can invoke and coordinate other AI agents; in read-only mode, this hint is hidden.

**Technical** :
- `rust/src/mcp.rs`, `rust/src/hooks.rs`, `rust/src/tools.rs`: added `is_browser_mcp_server()`, `enabled_browser_mcp_servers()`, and `browser_agent_invocation_guidance(read_only, ext_servers)`; gated the multi-agent browser invocation instruction in `server_instructions()` on `!read_only`, listed enabled non-denied browser MCP servers (`playwright`, `playwright-chrome`, `chrome-devtools`, `cua-driver`, etc.), and forwarded the same conditional guidance into `build_session_context_block()` so web MCP clients that ignore `initialize.instructions` (e.g. Gemini Web) receive it on their first tool call.
- `extensions/aistudio-bridge/protocol.js`, `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`, `LLM-GUIDE.md`: added `browser_upload` and `web_agent_sessions` to `WRITE_TOOLS`, added conditional `## Multi-agent delegation (browser rights active)` guidance to `buildSystemInstructions()` when `!cfg.readOnly` and browser invocation tools are available, synced `AUTOCONTINUE_VERSION` to `3.49.0`, and added unit + E2E coverage (`mcp::tests`, `hooks::tests`, `mcp_security_git`, `test-aistudio-bridge.js` #85).

## [3.48.0] - 2026-12-20 — Web Agent Multi-Session Orchestration, Clean Skills Discovery & Context Deduplication

### Added

**Plain** :
- **Web AI chats can open and coordinate worker tabs**: assistants on Gemini Web, Claude Web, AI Studio, or ChatGPT can spawn child chats in your active Chrome profile, switch models while keeping high/max effort, send prompts, read replies, and close tabs.

**Technical** :
- `rust/src/web_agent_sessions.rs`, `rust/src/tools.rs`, `rust/src/mcp.rs`: added the consolidated `web_agent_sessions` MCP tool (`detect_surface`, `list`, `spawn`, `configure`, `send`, `status`, `read`, `close`) operating over loopback CDP on the active Chromium profile without launching duplicate profiles or stealing focus; preserves `/u/N/` Google accounts, enforces `MAX_CONCURRENT_CHILDREN=3`, `MAX_SPAWN_DEPTH=1`, and a `require_max_effort` guard (default `high`), plus unit tests and `server_instructions` guidance.

### Fixed

**Plain** :
- **Cleaner skill list and leaner session context**: disabled Antigravity plugins stay hidden from `list_skills`, multi-line descriptions display cleanly, parallel startup calls no longer inject context twice, and paged reads skip false warnings.
- **No more cross-tab file leaks & reliable auto-send on Gemini Web (Pro / Trial)**: queued files now lock to their owning tab instead of leaking into other open tabs or browsers, and React/Base UI profiles wait for uploads to finish before sending cleanly.

**Technical** :
- `rust/src/skills.rs`: added multi-line YAML block scalar parsing (`>`, `>-`, `|`, `|-`) in `parse_skill_frontmatter()` and filtered out plugins marked `enabled: false` in `~/.gemini/config/config.json` (`load_gemini_disabled_plugins()`).
- `rust/src/mcp.rs` & `rust/src/hooks.rs`: `claim_context_injection()` now records `last_context_injected_by_client` immediately (with `release_context_injection()` rollback if empty) to prevent concurrent first-turn double injection; global fallback avoids stacking `~/.gemini/GEMINI.md` on top of `~/.claude/CLAUDE.md`.
- `rust/src/tools.rs`: forwarded `offset` and `limit` into `Read` `PreToolUse` hook payloads so ranged `read_file` calls do not trigger whole-file context warnings.
- `rust/src/mcp.rs`, `rust/src/server.rs`, `rust/src/aistudio.rs`: added atomic server-side attachment lease claiming (`SessionHub::claim_pending_attachments` / `release_pending_attachments`, `POST /api/attachments/claim` & `/api/attachments/release`, CDP `CLAIM_PENDING_ATTACHMENTS` / `RELEASE_PENDING_ATTACHMENTS`) with `session_id` enforcement, and smart `<input type="file">` scoring in `CDP_ATTACH_FILES` (skipping `webkitdirectory` and `capture` inputs).
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js` (#84), `regressions.json`: bumped `AUTOCONTINUE_VERSION` to `3.48.0`; filtered `pendingAttachments` per matched session (refusing to guess across multi-session servers or conflicting titles), enforced explicit `@Rebound Mcp/<project>` connector veto and stricter Jaccard/stopword `titleMatchScore`, added React/Base UI turn selectors (`[data-testid="model-response"]`, `[data-testid="user-prompt-bubble"]`, `section[aria-label="Gemini"|"You"]`), excluded sidebar `nav`/`aside` from `detectConnectorHints()` & `findSendButton()`, recognized StyleX `<span aria-hidden="true">` icon Send buttons, waited for React/Base UI upload spinners (`[role="progressbar"]` / `upload_progress` / disabled Send) before submitting, and added `form.requestSubmit()` + Lexical end-of-composer caret focus fallbacks.

## [3.47.4] - 2026-12-19 — Modal Animation Test Stability

### Fixed

**Plain** :
- **No visible change for users**: this release only makes an internal check of the new dialog fade-in reliable on slower machines.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`: bumped `AUTOCONTINUE_VERSION` to `3.47.4` (version sync only).
- `test-ui-browser.js` (6b): polls the guide modal opacity until the `@starting-style` entry transition settles instead of reading it after a fixed delay.

## [3.47.3] - 2026-12-18 — Gemini Base UI Auto-Continue Send/Anti-Duplicate Fix, Animated Modal Exits & Tab Slide Transitions

### Fixed

**Plain** :
- **Gemini Web (AI Pro) Auto-Continue sends cleanly without duplicating**: it no longer misclicks the Dictate button, submits reliably with a real click or Enter keypress, and stops pasting the same prompt twice.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`: bumped `AUTOCONTINUE_VERSION` to `3.47.3`; excluded `Dictate` / French dictation (`dictat\w*|dictee`) and toggle buttons (`aria-pressed !== null`) from `findSendButton()` and added `Dictate` to `micSelectors` in `getComposerSendState()`; hardened `submitPrompt()` to reuse an exact matching prompt already in the composer without re-inserting, skip `execCommand('delete')` on React/Lexical composers, require `textConfirmedInComposer` before treating an empty composer as submitted, replace loose `isSendConsumed()` with explicit disabled checks, and add a trusted `CDP_CLICK_POINT` fallback on `Send`.
- `rust/src/aistudio.rs`: switched unmodified `CDP_DISPATCH_ENTER` from `rawKeyDown` to `keyDown` so Chromium dispatches `\r` properly to React/Lexical editors.
- `test-aistudio-bridge.js` (#83) & `regressions.json`: regression coverage for Base UI `Dictate` exclusion, exact-prompt reuse, `CDP_CLICK_POINT` fallback, zero `execCommand('delete')` on Lexical, and empty-composer false-positive guard.

### Changed

**Plain** :
- **Dialogs now fade out instead of vanishing**: closing the guide, doctor, changelog, shortcuts, palette, rename, delete, factory-reset and recording dialogs plays a short, bounce-free exit, matching their existing entrance.
- **Tabs slide when you click them**: clicking between Projects, Studio, Integrate and Settings slides and fades the panel in tab order; keyboard shortcuts and auto-switches stay instant, and Reduced Motion disables it.
- **Smoother file-tree search sweep**: the scan line shown while an agent searches the tree no longer repaints on every frame.

**Technical** :
- `interface/app.css`: replaced the `modal-fond-in` / `modal-carte-in` keyframes on `.film-modal-fond` / `.film-modal` with opacity/transform transitions using `@starting-style` and `transition-behavior: allow-discrete` (entry unchanged, exit 0.12–0.14 s with `--ease-standard`); added `:root.vt-onglet` View Transition rules (`view-transition-name: panneau`, static root, `vt-onglet-sortie` / `vt-onglet-entree` driven by `--vt-dir`); `flux-bar-bg` now animates `transform: translateX` (`.pane-arbre` already clips with `overflow: hidden` + `contain: paint`).
- `interface/app.js`: added `ouvrirOngletAnime` wrapping `document.startViewTransition` for `[data-onglet]` / `[data-aller]` clicks only, falling back to the synchronous `ouvrirOnglet` without the API, with `ANIME` off, on a hidden document, or when the target tab is unchanged; skipped-transition rejections are swallowed, callback failures are logged.

## [3.47.2] - 2026-12-18 — Per-Session Plan Ownership & Parallel Session Isolation

### Fixed

**Plain** :
- **Stopped old or other-chat plans from hijacking Auto-Continue**: an unfinished task plan left over from a previous session or another chat on the same project is now ignored instead of being injected into your current conversation's follow-up prompts.
- **Isolated parallel chats sharing the same project**: when two browser tabs work simultaneously on the same MCP server, background jobs, active tool calls, and access requests from one chat no longer pause or interfere with the other chat.

**Technical** :
- `rust/src/harness.rs`, `rust/src/tools.rs`: added `session_id` and `session_title` metadata to `SessionPlan` (populated automatically on `plan_manage` `set`/`update` and synced on `set_session_title`), rendered `Session:` in `PlanStore::format_plan`, and exposed `goal`, `sessionId`, `sessionTitle`, and per-scope `scopes` in `PlanStore::summary_json`.
- `rust/src/jobs.rs`, `rust/src/server.rs`, `rust/src/aistudio.rs`, `rust/src/aistudio/tests.rs`: tagged `JobEntry`/`JobSnapshot` with `session_id` across `execute_command`, `start_job`, and `run_task`, filtered `/api/dashboard` jobs by `sessionId`, and exposed per-session `sessions` metrics (`runningJobs`, `activeCalls`, `pendingAccessCount`, `pendingAccessSummary`) plus `planSessionId`/`planSessionTitle`/`planGoal`/`planScopes` in `fetch_autocontinue_ground_truth`.
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: added `titleMatchScore` (token-overlap resilient to articles/wording drift), per-session matching in `resolveScopedGroundTruth`, and unified `isPlanRelevantToSession` across `classifyTurnState`, `buildContinuationPrompt`, and the cockpit drawer so stale or foreign-session incomplete plans never trigger `mcp_plan_remaining` or leak `nextStepTitle`; added unit tests in Rust and test #82 in `test-aistudio-bridge.js`.

## [3.47.1] - 2026-12-18 — CSS Easing Tokens, Zero-Warning Rust Build & E2E Stability

### Changed

**Plain** :
- **Unified Studio animation curves into reusable CSS tokens**: consolidated 40 hard-coded animation easing curves into shared theme tokens and removed an unused legacy keyframe animation, keeping visuals identical while simplifying maintenance.

**Technical** :
- `interface/app.css`: defined `--ease-expo` (`cubic-bezier(0.16, 1, 0.3, 1)`) and `--ease-standard` (`cubic-bezier(0.4, 0, 0.2, 1)`) alongside `--ease-out`, replaced 40 hard-coded `cubic-bezier(...)` literals with their matching tokens, and removed unused `@keyframes fond`.

### Fixed

**Plain** :
- **Cleaned up Rust release compiler warning & stabilized browser Projects reload test**: silenced a `dead_code` warning on a test-only constant and eliminated a timing race in the browser UI test suite after page reloads.

**Technical** :
- `rust/src/tools.rs`: gated `SIDE_EFFECT_TOOLS` behind `#[cfg(test)]` (referenced exclusively by `rust/src/aistudio/tests.rs`).
- `test-ui-browser.js`: replaced the fixed 120 ms post-reload delay in scenario `6c` with a real DOM state poll waiting for rendered project cards and persisted group headers.

## [3.47.0] - 2026-12-18 — Unified Draft/Attachment Engine & Configurable Agent Inactivity Indicator/Alerts

### Added

**Plain** :
- **Live agent inactivity timer across Studio Solo, Studio Multi, and Sessions**: see at a glance how long an agent has been inactive (`Idle · 7m`) in the Studio live status pill, on every Multi-project tile, and on session cards/rows, computed from real tool actions rather than SSE keep-alive pings.
- **Configurable agent inactivity notification (default 5 min, adjustable 0–120 min)**: when an agent that was working stops acting for longer than your configured threshold, Rebound displays an in-app banner alert and sends a native OS notification + gentle chime (including in the background system tray); adjust or disable (`0`) right from Studio **Display → Idle alert (min)**.
- **Configurable idle-draft auto-send delay in the Auto-Continue drawer**: customize the pause countdown (`3–120s`, persisted locally) directly next to the `Auto-send idle draft` toggle.

**Technical** :
- `rust/src/mcp.rs`, `rust/src/ui/prefs_snippets.rs`, `rust/src/ui/tray_alerts.rs`, `rust/src/ui/tests.rs`: added `McpSession.last_action_at` (updated exclusively on real tool calls, preserved across stateless session merges, exposed as `lastActionAt` with accurate `idleSec`), whitelisted/persisted `agentIdleAlertMin` (default `5`, clamped `0..120`) and `notifSound`, wired `evaluate_session_idle_alerts()` into background tray monitoring, and added Rust unit tests `idle_sec_tracks_last_tool_action_ignoring_sse_pings` and `agent_idle_alert_prefs_and_evaluator_honor_configurable_threshold`.
- `interface/{index.html,app.js,app.css,textes.json}`, `test-ui-browser.js`: added `#ed-idle-alert-min` in Studio Display popover, live 1s inactivity tickers on `#live-statut`, `.multi-tile-status`, `.sess-card-idle`, and `.session-row-detail`, cross-project idle alerts in `evaluerAlertesBlocage()`, FR/EN i18n keys, and browser QA scenario `6h`.

### Fixed

**Plain** :
- **Eliminated stuck `Draft` locks when images/files are attached alongside text**: pasting screenshots or files together with a message (or alone) now runs the exact same idle auto-send countdown (`Draft 10s` → `Draft 1s`), Enter-to-Queue, and one-click `Send` / `Cancel` / `Keep draft` controls on both the pill and drawer, while holding cleanly during active uploads or while the site's Send button is disabled.
- **Prevented infinite auto-send loops and added Claude.ai attachment detection**: `sendExistingUserDraft()` verifies actual submission before clearing Draft state (pausing auto-send on that draft if the site rejects it), paste/drop/file events reset countdown and queue timers cleanly, and Claude.ai now detects staged attachments identically to Gemini Web.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: refactored `inspectComposerDraft()` to inspect attachments and text independently (`kind: 'mixed' | 'attachment' | 'text' | 'none'`, `hasAttachment`, `hasText`, `uploading`, multi-attachment count in `gemini.inspectComposerAttachment()`), generalized `resolveQueuedDraftAction()` / `sendExistingUserDraft()` / `formatPillSummary()` / pill & drawer controls / `onDocInput` / `onDocKeydown` / `onDocComposerPasteOrDrop` / `onDocFileChange` across all draft kinds, added `claude.findComposerZone()` + `claude.inspectComposerAttachment()`, bumped `AUTOCONTINUE_VERSION` to `3.47.0`, and added test #81.

## [3.46.5] - 2026-12-17 — Idle Draft Auto-Send (10s Countdown), Pill Send/Cancel & Enter-to-Queue

### Added

**Plain** :
- **Automatic idle draft sending after typing pause (`Draft 10s` + `Cancel`, ON by default)**: if you type a message in the Gemini Web or Claude.ai composer and stop typing after the turn ends, Auto-Continue counts down visibly on the pill (`Draft 10s` -> `Draft 1s`) and automatically submits your draft alone (no `Continue` prefix) so tabs never stall in `Draft` — with one-click `Cancel` right on the pill (`Keep draft` in the drawer), instant reset if you keep typing, and a drawer toggle to turn it off.
- **One-click `Send` directly on the floating pill**: send your draft immediately without waiting for the countdown or opening the drawer.
- **Enter-to-Queue while streaming (`Live · Queued`)**: pressing `Enter` on your typed message while the model is still responding queues it for immediate single-shot submission as soon as the turn finishes, and cancels cleanly if you edit/clear the text or click `× Queue`.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: enabled `DEFAULT_CONFIG.autoSendIdleDraft = true` (`idleDraftDelaySec: 10`, persisted via `rebound_ac_autosend_draft_v1`), added pure `resolveQueuedDraftAction()` (gating on `isTyping` / `isGenerating` / `pendingUserTurn` / `idleDraftPausedSig` rather than stale background `activeElement`), `sendExistingUserDraft()` (with CDP click/Enter fallback), `onDocKeydown` Enter-while-busy queueing (`queuedDraftSig`), `onDocInput` reset/cancel guards, `formatPillSummary()` states (`Live · Queued`, `Queued`, `Draft Ns`), pill `.send-mini` / `Cancel` / `.queue-mini` buttons, drawer `Queued draft` / `Keep draft` controls, bumped `AUTOCONTINUE_VERSION` to `3.46.5`, and added test #80.

## [3.46.4] - 2026-12-17 — Gemini Web React/Lexical Anti-Duplicate CDP Insertion, Dock Isolation & One-Click Draft Send

### Fixed

**Plain** :
- **Eliminated 2x/3x duplicated Auto-Continue prompts on Gemini Web React/Base UI (Google Pro AI accounts)**: React/Lexical composers now receive a single trusted CDP text insertion directly (skipping `execCommand` + `replaceChildren()` DOM corruption and preventing double CDP re-insertions while the Send button mounts), with native `deleteBackward`/`deleteForward` editing commands in background windows.
- **Isolated third-party Gemini effort dock (`#gm-neon-dock-wrap`) from Auto-Continue**: dock buttons mounted directly above the composer can no longer be mistaken for Send, Confirm, or attachment controls.
- **Improved Draft Lock handling (`Send draft` button + Enter-while-generating fix)**: pressing Enter while Gemini is still streaming no longer triggers a fake submit grace period, and the Draft Lock banner now offers a one-click `Send draft` button alongside `Ignore & continue`.

**Technical** :
- `rust/src/aistudio.rs`: attached Chromium editing commands `deleteBackward` / `deleteForward` on `CDP_PRESS_KEY` for plain `Backspace` / `Delete` so background React/Lexical tabs clear existing composer text natively.
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: added `isReactLexicalComposer` CDP-first single-shot guard (`cdpInsertAttempted`) in `gemini.submitPrompt()` with quiet `CDP_CLICK_POINT` focus fallback and 180 ms Lexical commit poll, removed `inserted &&` false-negative fallback to `replaceChildren()` in `setEditableValue()`, split single-newline Lexical paragraphs in `isStaleAutoContinueText()`, excluded `#gm-neon-dock-wrap` alongside `#rebound-autocontinue-host` across Gemini adapter queries and DOM listeners, kept `composerDraftArmed` when Enter is pressed mid-stream, added `Send draft` action in the Draft Lock drawer row, bumped `AUTOCONTINUE_VERSION` to `3.46.4`, and added test #79.

## [3.46.3] - 2026-12-17 — Brave Downloads Fix, Redesigned Auto-Continue Draft Engine & Gemini React/Base UI Send/Yes Fix

### Fixed

**Plain** :
- **Restored native Brave / Chrome downloads (choose save folder & open downloaded files)**: stopped overriding Chromium's browser-wide download manager via CDP `Browser.setDownloadBehavior` on connect, which disabled "Ask where to save each file" and blocked opening files from the Downloads panel in Brave.
- **Fixed Gemini Web React / Base UI (`Neon High` / Google Pro AI) Auto-Continue follow-up `↪ Yes`, blue `↑` Send button, and double-paste `Auto OFF` bug**: Auto-Continue now clicks `↪ Yes` follow-up pills reliably, detects the icon-only blue `↑` Send button inside the React/Base UI composer, and no longer duplicates its own prompt or switches to `Auto OFF` when clearing/inserting text in React/Lexical editors.
- **Eliminated stuck `Draft` locks in Gemini Web & Claude Auto-Continue**: replaced the brittle blacklist-based draft detector with a unified engine that cross-checks positive DOM attachment evidence against the app's native Send button state (`enabled` / `disabled` / `mic_only`), ignores localized/model placeholders and Rebound's own auto-injected prompts, bounds composer/zone scanning strictly outside conversation turns, and adds a live Draft diagnostic + one-click `Ignore & continue` escape hatch in the drawer.

**Technical** :
- `rust/src/aistudio.rs`, `rust/src/aistudio/tests.rs`: removed browser-wide CDP `Browser.setDownloadBehavior` and `default_downloads_dir()` (added regression assertion `!saw_download` in mock CDP handshake test); passed `"commands": ["selectAll"]` on `Input.dispatchKeyEvent` for `Ctrl+A` / `Cmd+A` in `CDP_PRESS_KEY` so React/Lexical editors actually select all in background tabs.
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: replaced blacklist heuristics in `hasComposerAttachment()` with positive-evidence `inspectComposerAttachment()`, added `inspectComposerDraft()` single source of truth + `getComposerSendState()` + `recordAutoInjectedPrompt()` + post-submit `lastUserSubmittedText` residual suppression + `dismissedDraftSig`, bounded `findComposerZone()` and scored `findComposer()`, stripped `<svg>`/`[aria-hidden="true"]`/arrow glyphs/ligatures in `cleanButtonLabel()`, expanded `gemini.findConfirmButton()` to turn-adjacent & post-turn follow-up pill containers (`↪ Yes`), added `button[type="submit"]` + React/Base UI composer-zone icon-only `↑` Send button detection in `gemini.findSendButton()`, removed destructive `composer.replaceChildren()` before `CDP_INSERT_TEXT` in `submitPrompt()` (gating CDP re-insert on actual text mismatch or `disabled`/`mic_only` send state), handled inline-concatenated duplicates in `isStaleAutoContinueText()`, guarded `actAfterSettle()` re-entrancy, added drawer Draft lock diagnostic + `Ignore & continue` button, bumped `AUTOCONTINUE_VERSION` to `3.46.3`, and added tests #77 and #78.

## [3.46.2] - 2026-12-17 — Hardened 90%+ Auto Wrap-Up, Strict Draft Protection, Stale Plan Filtering & Multi Timeline Rewind

### Added

**Plain** :
- **Rewind & replay in Studio Multi**: the bottom timeline bar (`▶`, `◀ / ▶`, scrubber, `0.5x–4x` speed, `● Live`, `⏺ Record replay`) now works in Studio Multi view across all visible project tiles, highlighting the focused tile as you step backward or replay activity.

**Technical** :
- `interface/index.html`, `interface/app.css`, `interface/app.js`, `test-ui-browser.js`: unhid `.tl-scrub-group` in `.zone-studio.vue-multi` (hiding only Solo `.tl-sessions-anchor`), added unified chronological `multiTimeline` capture in `ingererSceneMulti()`, per-step tile focus (`.multi-tl-focus`), `entreeOverride` rendering in `rendreCodeTuileMulti()`, multi-tile animated replay (`rejouerEtapeMultiAnimee()`), and browser QA scenario `6g`.

### Fixed

**Plain** :
- **90%+ auto wrap-up strictly stops sessions before model downgrade**: when Gemini Web 5h or Claude.ai session quota reaches `90%!`+, Auto-Continue now forces a single mandatory wrap-up handoff (even over Continue/Confirm buttons, custom prompts, or unfinished code blocks), automatically stops on the following turn even if the model omits `[REBOUND_DONE]`, hard-stops immediately at `>=98%` or upon detecting a model-downgrade banner, and syncs live quota across tabs.
- **No more false `Done` when an assistant mentions `[REBOUND_DONE]` in prose or inline code**: inline `<code>`/`<pre>` protocol tags and prose mentions (e.g. `without [REBOUND_DONE]`) no longer stop Auto-Continue prematurely.
- **Hardened Gemini Web React UI `Draft` & duplicate-send guards**: `getEditableText()` ignores empty-composer placeholders (`Ask Gemini`, `[aria-hidden="true"]`, `[data-placeholder]`), `hasComposerAttachment()` ignores React/Base UI turns, `isMcpConnectingText()` handles multi-line/bullet chrome (`Answer now` + `Connecting to Rebound Mcp/...`), and `actAfterSettle()` refuses to re-send an identical prompt already visible as the latest user turn.
- **Auto-Continue never hijacks or duplicates your typed draft**: leaving a message in the Gemini Web or Claude composer now always holds Auto-Continue in `Draft` instead of merging `Continue (relance auto #N)` with your text or concatenating duplicates if the editor fails to clear.
- **Old abandoned plan scopes no longer leak into Auto-Continue**: stale pending steps from old worktree/branch scopes (>1h older than the active plan) are excluded from the live plan summary.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: added centralized `gateQuotaWrapUp()` in `classifyTurnState()` covering all automated actions (`send_prompt`, `click_continue`, `click_confirm`, `attach_and_send`, `send_retry`, `click_retry`, non-terminal `extract_media`), added `state.sessionWrapUpSent` single-turn wrap-up lock + `exhausted` (`>=98%`) + `parseModelDowngradeBanner()` / `detectModelDowngrade()` hard stops, prioritized `resolveEffectiveUsageQuota()` ahead of `customPrompt` and `hasUnclosedCodeFence()` in `buildContinuationPrompt()`, allowed `ratio > 1.0` in `parseGeminiUsageResponse()`, refreshed `pollGeminiUsage()` before turn decisions & on CDP ticks with `localStorage` cross-tab sync, added `wrapDomCodeProtocolTags()` + `hasLiveProtocolTag()` meta-mention filtering, blocked automated sends on non-stale user drafts (`allowStaleOnly` + pre-send mismatch guard), bumped `AUTOCONTINUE_VERSION` to `3.46.2`, and added tests #73/#74/#75.
- `rust/src/harness.rs`: sorted `PlanStore::summary_json()` by descending `updatedAt` and skipped abandoned scopes older than 1 hour relative to the newest scope, with unit test `plan_store_summary_ignores_stale_other_scopes`.

## [3.46.1] - 2026-12-16 — Auto-Continue Draft Stability & Highlighted Folder Icons

### Changed

**Plain** :
- **Prominent custom folder icons**: when a project folder defines its own icon (`desktop.ini`, `.directory`, `favicon.*`, `icon.*`, `logo.*`), it now stands out cleanly across project cards, Studio Multi tiles, the top bar, KPI/Settings/Integrate banners, and the Gemini Web / AI Studio cockpit pills.

**Technical** :
- `rust/src/icon.rs`, `rust/src/ui.rs`, `rust/src/ui/permanents.rs`, `rust/src/aistudio.rs`: added TTL-cached `has_project_icon()` and `project_icon_data_url_with_flag()`, exposed `hasCustomIcon` in `/api/mcp` (`instances`, `permanentes`, top-level) and AI Studio / Auto-Continue ground truth, and added `X-Rebound-Icon-Kind` response header on `/api/project-icon`.
- `interface/app.js`, `interface/app.css`, `extensions/aistudio-bridge/{autocontinue.js,content.js}`: added `.has-custom-ico` / `.pill-ico.custom` framed emblem styling (32px on project cards, 22px on Studio Multi tiles, top bar, and browser pills) and matched-project icon display on the Gemini Web cockpit pill.

### Fixed

**Plain** :
- **Stopped `Draft ↔ Check` flickering and long `Draft` stalls in Auto-Continue**: keeping a draft in the composer while an MCP background job runs no longer alternates between `Draft` and `Check` every second or stays stuck indefinitely once typing has paused.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: preserved `composer_draft` and `composer_attachment` statuses during `settleMs` re-checks in `evaluatePage()`, allowed idle non-typing drafts to escalate cleanly after `busyFallbackMs` in `classifyTurnState()`, hardened `hasComposerAttachment()` against icon-only/wrapper false positives, bumped `AUTOCONTINUE_VERSION` to `3.46.1`, and added test #72.

## [3.46.0] - 2026-12-16 — Persistent Recordings Library, Saved Sessions Archive & Replay Capture

### Added

**Plain** :
- **Non-intrusive Recordings library dock**: stopping a Studio video recording no longer forces a fullscreen modal or loses your video when clicking outside; recordings persist on disk with configurable retention, pinning, renaming, live MP4 encoding progress, and explicit MP4 vs raw download actions.
- **Saved Sessions & read-only Archive mode**: save any Studio session (or auto-checkpoint on project switch and clean shutdown), export/import `.rebound-session.json` snapshots, and reload past sessions into the timeline in read-only Archive mode with one-click Return to Live (buffering live events without loss).
- **Synchronized Record Replay**: capture the animated timeline replay automatically from step 1 or the current step at 1x/2x/4x speed, with automatic stop at the end of the timeline and deposit into the Recordings library.

**Technical** :
- `rust/src/ui/film.rs`, `rust/src/ui.rs`, `rust/src/ui/tests.rs`, `rust/tests/ui_server.rs`: persisted recordings under `<data_dir>/recordings/<id>/` (`meta.json`, `raw.*`, `film.mp4`) with restart recovery, `ffprobe` JSON duration probing, streaming FFmpeg `-progress pipe:1` percentage updates, non-destructive `GET /api/film-fichier` with HTTP `Range` (206) support and explicit `variant=mp4|raw`, configurable retention respecting pinned items, `GET /api/films`, and `POST /api/film-action` (`pin`, `unpin`, `rename`, `retry-compress`, `delete`, `prune`).
- `rust/src/sessions_archive.rs`, `rust/src/server.rs`, `rust/src/ui.rs`, `rust/tests/scene_server.rs`: added versioned session snapshot storage under `<hist_dir>/sessions/<id>.json` (secret-path filtering, 500-event / 8 MB budget, pinned-aware retention, deduplicated auto-checkpoints on project switch and shutdown) plus `/api/sessions-saved`, `/api/sessions-save` (including JSON import), and `/api/sessions-saved/action`.
- `interface/index.html`, `interface/app.js`, `interface/app.css`, `interface/textes.json`, `test-ui-browser.js`: added `#recordings-dock`, `#rec-status-pill`, `#sessions-archive-pop`, `#tl-archive-badge`, `#filmer-replay` / `#replay-rec-pop`, non-destructive close safeguards on `#film-modal`, and browser QA scenario `6f`.

### Fixed

**Plain** :
- **Weekly quota no longer triggers 90%+ auto session wrap-up**: reaching 90%+ on the 7-day weekly quota (Gemini Web `7d` or Claude.ai weekly banners) remains displayed for visibility but no longer cuts sessions short; only the rolling 5-hour / session quota triggers auto wrap-up.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: scoped `getLiveUsageQuotaSnapshot()`, `applyGeminiUsageSample()`, `resolveEffectiveUsageQuota()`, and `parseClaudeUsageWarningBanner()` to ignore weekly / `gemini_7d` quotas for auto wrap-up while keeping `7d` visible in the Gemini Usage Monitor card, bumped `AUTOCONTINUE_VERSION` to `3.46.0`, and added test #71.

## [3.45.5] - 2026-12-16 — Gemini Web React / Base UI Auto-Continue Fix

### Fixed

**Plain** :
- **Gemini Web Auto-Continue on new React / Base UI accounts (Google Pro AI)**: detects model/user turns, response toolbars, composer inputs, and MCP connector hints on Gemini's new React frontend instead of stalling in `Watch` (`no_turn_text`).

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: added React/Base UI ARIA turn group selectors (`Gemini (turn N)` / `You (turn N)` + localized equivalents) and structural `Response actions` toolbar fallback to `gemini.findModelTurns()` / `findUserTurns()`, unified earlier-turn detection (`isGeminiTurnAncestor`) across `isGenerating()` / `findContinueButton()` / `findConfirmButton()` / `findAllowButton()`, expanded `GEMINI_RESPONSE_ACTIONS_QUERY` / `GEMINI_CHROME_STRIP` (`[role="toolbar"]`), `findComposer()` (`Ask Gemini` / `textarea`), `detectRateLimit()` and `detectConnectorHints()`, bumped `AUTOCONTINUE_VERSION` to `3.45.5`, and added DOM test #70.

## [3.45.4] - 2026-12-16 — Gemini Web Auto-Continue `no_turn_text` Fix

### Fixed

**Plain** :
- **Gemini Web Auto-Continue (`Watch` / `no_turn_text`)**: no longer gets stuck on `Watch` when a trailing hidden/empty `model-response` shell sits at the bottom of the chat or when turn text lives inside a nested content container or shadow root.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: updated `gemini.findModelTurns()` to add `structured-content-container, .response-container-content` fallback selectors and trim trailing invisible or stray empty `model-response` shells (while preserving genuine pending unanswered user turns), hardened `gemini.extractTurnText()` with dedicated content-container, open `shadowRoot` (`collectNodeTextWithShadow`), and `innerText` fallbacks, bumped `AUTOCONTINUE_VERSION` to `3.45.4`, and added DOM test #69.

## [3.45.3] - 2026-12-16 — Full Animated Studio Timeline Replay & AI Studio Pill Fix

### Changed

**Plain** :
- **Full animations during Studio timeline replay**: pressing Play now replays every step with full live animations—tree opening, agent cursor, diff erase/typing, read-scan, terminal streaming, and minimap—at the chosen speed (0.5x–4x).
- **Studio binary notices & menu transitions**: binary file previews now animate on entry with a subtle scan sweep, and Studio menus/popovers/drawers animate smoothly on both open and close.
- **AI Studio floating pill**: no longer renders as an empty dark capsule on startup or overlaps the right-hand Run Settings sidebar (*Safety settings* → *Edit*).
- **Gemini Web Auto-Continue (`Live` & `Draft`)**: exits `Live` immediately once the response toolbar is visible even with a stale loading avatar, ignores icon-only/blank buttons in empty attachment shells, and adds a 2.2s post-submit grace window so `Draft` does not re-trigger while Angular clears the composer.

**Technical** :
- `interface/app.js`, `interface/app.css`, `test-ui-browser.js`: enriched `pousserTimeline` snapshots (retaining up to 30 full diff snapshots plus read/cmd/ext/web/meta metadata), added `rejouerEtapeAnimee` / `rejouerCmdAnimee` / `boucleReplay` with generation-based cancellation and speed scaling across `afficherFichierEditeur` and `animerLectureEditeur`, added `.studio-binary-notice` entry/scan animations for binary files in Solo & Multi, added `@starting-style` + `allow-discrete` open/close transitions on popovers, menus, and the Session drawer, and asserted live DOM animations during replay in test `6d`.
- `extensions/aistudio-bridge/content.js`, `test-aistudio-bridge.js`: added `.pill:empty { display: none; }`, immediate `renderPill()` (`Rebound · Connecting...`) + `positionWrapAboveChatBar(true)` on mount before `GET_STATE`, `input` fallback and right-hand sidebar clearance (`ms-right-side-panel`, `[class*="run-settings"]`, `aside`) in `positionWrapAboveChatBar()`, and bumped `BRIDGE_VERSION` to `3.45.3`.
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: returned `false` in `gemini.isGenerating()` as soon as no Stop button is present and response actions are visible, excluded `state.status === 'generating'` from `evaluatePage()` O(1) idle skips, filtered icon-only/blank buttons in `hasComposerAttachment()`, added `lastUserSubmitAt` 2.2s post-submit grace against transient `Draft` re-entry, bumped `AUTOCONTINUE_VERSION` to `3.45.3`, and added DOM behavioral tests #67 and #68.

## [3.45.2] - 2026-12-16 — Topbar Un-Compact Fix After Window Resize

### Fixed

**Plain** :
- **Topbar navigation labels restore after resizing**: shrinking then enlarging the window now reliably restores full navigation tab labels, the app title, funnel status text, and the Command Palette button instead of staying stuck in icon-only mode.

**Technical** :
- `interface/app.js`, `test-ui-browser.js`: removed the erroneous `extraMargin` subtraction on the fixed 8px grid column gap between `.onglets` and `.barre-droite` in `barreDeborde()` (which latched `lastTopbarCompactLevel` upward forever since `uncompactMargin >= 8`), while keeping hysteresis on `droite.clientWidth - margin`, and added regression test `6c2`.

## [3.45.1] - 2026-12-16 — Live Tunnel Sync, Multi Filter Bar & Auto-Continue Draft Fix

### Fixed

**Plain** :
- **Live tunnel switching from Settings**: changing or resetting the tunnel mode (global or per-project) now updates active project instances immediately instead of requiring a manual restart.
- **Studio Multi filter bar layout**: removed wasted space on the left of the Multi filter bar and widened the "Filter tiles…" input so its placeholder text is no longer clipped.
- **Auto-Continue no longer sticks in Draft**: cleared the Draft state reliably once typing pauses or a message with text/attachments is sent, and ignored upload/add buttons inside preview wrappers.

**Technical** :
- `rust/src/server.rs`, `rust/src/ui.rs`, `rust/tests/ui_server.rs`: added optional `persist` flag on `POST /api/set-tunnel`, wired `sync_live_tunnel_mode` on settings save, `_resetAll`, `_resetKey`, `_preset=inherit`, and `_cloneFrom`, and added integration coverage.
- `interface/app.css`: left-aligned `.studio-multi-bar` and widened `.studio-multi-filter` (`flex: 1 1 190px; min-width: 165px; max-width: 340px`).
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: scheduled a re-evaluation timer when `isActivelyTypingDraft` pauses, cleared `composer_draft`/`composer_attachment` on manual Enter/Send submit, honored `hasExplicitCompletionCue` in early attachment/draft guards, and ignored add/upload buttons in `hasComposerAttachment`.

## [3.45.0] - 2026-12-16 — Virtual Keyboard, Studio v3, Multi-Platform Quotas & UI Polish

### Added

**Plain** :
- **Independent virtual keyboard & keyboard protection**: AI agents can type and send background shortcuts (single keys, chords, or sequences) with a live keystroke banner under the virtual cursor without touching your physical keyboard or focus.
- **Background browser file upload**: attach project files directly to open Chromium tabs (such as Google Colab, Google Drive, or web forms) without opening OS file dialogs or stealing focus, while keeping folder and secret guards active.
- **Native Gemini Web & Claude.ai quota tracking**: live 5h/7d usage monitoring on Gemini Web (isolated per account) and 90% session wrap-up detection on Claude.ai, plus per-profile prompt style memory.
- **Flexible Projects view & Studio Exploration Radar**: switch between comfort/compact grid and list layouts with 8 sort modes, favorites, and drag-and-drop; when no preview page is active, Studio shows a live Exploration Radar and search cursor.

**Technical** :
- `rust/src/virtual_mouse.rs`, `rust/src/mcp_hub.rs`, `rust/src/security.rs`, `rust/src/config.rs`, `rust/src/tools.rs`, `rust/src/mcp.rs`, `rust/src/ui.rs`, `rust/tests/repo_guards.rs`: added chord/sequence resolution (menu `WM_COMMAND` + Edit messages + explicit fail-closed errors), GDI keystroke banner, `rules.protectUserKeyboard`, and static API guard.
- `rust/src/browser_upload.rs`, `rust/tests/browser_upload_cdp.rs`: added `browser_upload` CDP tool supporting static `<input type="file">` and dynamic file choosers with jail/secret enforcement.
- `extensions/aistudio-bridge/{gemini-usage-main.js,autocontinue.js,manifest.json}`: added Gemini Web usage tracker, Claude.ai 90% adapter, and per-profile `promptPreset` persistence.

### Changed

**Plain** :
- **Studio bottom bar & Multi-Project parity**: replay edits step-by-step from any point, start recording directly from the bottom bar, inspect a cleaner Plan popover, and switch target projects, Undo, search, or open IDE directly in Multi mode.
- **Streamlined Integrate hub & editable turn cap**: clearer 4-step setup for AI Studio and Gemini Web, direct click-to-edit Max Consecutive Turns (`0` for unlimited) with quick presets, and Cloudflare Quick Tunnel guidance plus `Ctrl+K` reconnect.
- **Cleaner Changelog & responsive UI animations**: technical details are hidden by default with version summaries and fast pagination; Solo/Multi buttons stay anchored across all window shapes with smooth micro-interactions honoring Reduced Motion.

**Technical** :
- `interface/{index.html,app.js,app.css,textes.json,modules/integrate.js}`: unified Solo/Multi controls, refactored bottom timeline/Plan/Record bar, added Projects layout/sorting/DnD, added Exploration Radar and reduced-motion-safe animations, and paginated Changelog rendering.

### Fixed

**Plain** :
- **Full Trust now prefers "Always allow"**: when Full Trust mode is enabled, the web Auto-Continue helper prioritizes "Always allow" / "Toujours autoriser" prompts instead of "Allow once", while keeping standard mode scoped to single-use approvals.
- **Reliable isolated config directory**: passing `--config-dir` now always takes precedence over inherited home environment variables during CLI commands.

**Technical** :
- `rust/src/aistudio.rs`, `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: propagated `trustMode` in `GET_AUTOCONTINUE_GROUND_TRUTH`, updated `isAllowButtonLabel` scoring and both `findAllowButton` adapters, and added regression coverage.
- `rust/src/config.rs`: checked `CUSTOM_HOME_OVERRIDE` ahead of `REBOUND_MCP_HOME`/`EASY_MCP_HOME` in `easy_mcp_home()`.

## [3.41.1] - 2026-12-15 — English Default Language & 100% English Showcase Media

### Changed & Fixed

**Plain** :
- **English by default on fresh installs**: when no language preference is saved yet, the dashboard, native window, and helper scripts now start in English instead of following the OS locale (French remains one click away in the top bar or Setup Guide).
- **100% English showcase visuals**: refreshed all README screenshots and live-edit GIF/MP4 captures directly from the release binary in English (`showcase-studio.png`, `showcase-multi.png`, `showcase-integrate.png`, `showcase-aistudio.png`, `showcase-guide.png`, `showcase-demo.gif`, `showcase-demo.mp4`).

**Technical** :
- `rust/src/ui.rs`, `rust/src/native_ui.rs`, `reglages/donnees.ps1`, `reglages/test-donnees.ps1`: defaulted `current_lang()`, `detect_ui_lang()`, and `Get-Langue` to `"en"` when `interface.json` has no valid `langue` key; updated unit assertions in `reglages/test-donnees.ps1`.
- `scripts/capture-showcase.js`, `medias/showcase-*`: explicitly wrote `interface.json` with `{ langue: "en", theme: "nuit" }` and recaptured all PNG, GIF, and MP4 showcase media from the `v3.41.1` release binary.

## [3.41.0] - 2026-12-15 — Visual Integrate Hub, AI Studio & Gemini Web Command Center & Unfocused Panel Fix

### Added & Fixed

**Plain** :
- **Visual Web AI cards on the Integrate tab**: pick from 6 ready-to-open cards (Claude.ai, ChatGPT, Gemini Web with direct bridge shortcut, Grok, Mistral Le Chat, and Perplexity) that automatically copy your MCP link on click.
- **Redesigned Google AI Studio & Gemini Web command center**: clearer connection banner with live status dot, side-by-side AI Studio and Gemini Web launch cards, dedicated Browsers list with one-click activation link copy, visual Autopilot mode cards (*Full Auto*, *Read Auto*, *Manual*), quick toggles, turn-limit selector, and clean collapsible *Advanced tuning* / *Swarm* / *Extension* sections.
- **Reliable tab transitions even when the window is unfocused**: switching dashboard tabs while another app has focus no longer pauses panel entrance animations at invisible opacity.

**Technical** :
- `interface/modules/integrate.js`, `interface/app.css`, `interface/textes.json`: added 6-card `.integrer-web-grid` on Tab 0, rebuilt Tab 1 (`renderAiStudioPane`) with `.ais-hero-card`, `.ais-launch-grid`, `.ais-cmd-grid` (Browsers + Autopilot mode cards/switches/turn segments + collapsible advanced tuning), `.ais-surf-bar`, full FR/EN i18n keys, and sized `.ais-hero-acts .input-compact` so the browser selector never truncates.
- `interface/app.css`: exempted `.panneau:not([hidden])` from `body.hors-focus` / `body.en-veille` `animation-play-state: paused` so tab panels remain visible when navigated programmatically or while unfocused.
- `scripts/capture-showcase.js`, `medias/showcase-aistudio.png`, `publish.json`: added automated capture and publication of the redesigned AI Studio & Gemini Web tab screenshot.

## [3.40.0] - 2026-12-15 — Redesigned Integrate UI, Auto Multi-File Downloads, Web-Tool Guard & Low-Spec Perf

### Added

**Plain** :
- **Automatic multi-file downloads**: Chromium's "Download multiple files?" confirmation prompt no longer blocks downloads in CDP sessions or supported web AI sites (AI Studio, Gemini, Claude, ChatGPT, Grok, Mistral Le Chat, Perplexity, and localhost).
- **Web-tool safety guard**: when Google Search, URL Context, or Google Maps is enabled on Google AI Studio, side-effect tools automatically switch to confirmation mode (`Read Auto`) while keeping reads automatic.
- **Faster file reading & searching (Desktop Commander-inspired)**: `read_file` now supports negative `offset` values (e.g. `offset: -50` to tail the last 50 lines of a log), and `search_files` adds `files_only: true` plus configurable `max_results` (`1..1000`).
- **Redesigned Integrate tab & Setup Guide**: clean project switcher, hero MCP URL card with direct Web AI links, tabbed 1-client-at-a-time snippets (including **Claude Desktop / Antigravity / Cursor**, Claude Code CLI, Codex CLI, VS Code, Gemini CLI), collapsible AI Studio & Server sections, fixed widget theme selector, and a 30-second Tailscale checklist in Step 3 of the Setup Guide.
- **Smoother UI on low-spec PCs (zero visual regression)**: CSS layout containment on high-churn feeds, background timer pausing when hidden, and automatic disabling of GPU-heavy `backdrop-filter` blurs/transitions in Reduced Motion mode.
- **Real showcase visuals & streamlined README**: added real live-edit GIF/MP4 demos and Studio / Multi-Project / Integrate / Setup Guide screenshots directly to the README.

**Technical** :
- `rust/src/aistudio.rs`, `extensions/aistudio-bridge/{manifest.json,background.js,content.js}`, `rust/src/aistudio/tests.rs`, `test-aistudio-bridge.js`: sent CDP `Browser.setDownloadBehavior` (`behavior: "allow"`, OS Downloads dir via `default_downloads_dir()`), added `contentSettings` permission + `chrome.contentSettings.automaticDownloads.set` for AI/local hosts, and enforced `webToolsActive` in `check_backend_mode_gate` and `background.js`/`content.js`.
- `rust/src/tools.rs`: added negative-offset tail slicing to `read_file` and `files_only` / `max_results` parameters to `search_files`.
- `interface/modules/integrate.js`, `interface/app.css`, `interface/app.js`, `interface/index.html`, `interface/textes.json`: rebuilt the Integrate panel layout, fixed `#theme` lookup in the Widget Builder, added Tailscale 30s steps and Antigravity hints, added `contain: layout style` + reduced-motion blur stripping, and guarded `reflexionTic` with `!document.hidden`.
- `scripts/capture-showcase.js`, `medias/showcase-*`, `README.md`, `publish.json`: captured real release-binary showcase media (PNG/GIF/MP4), rewrote `README.md` for fast scanning, and published all showcase assets.

## [3.39.2] - 2026-12-15 — Canonical Tool Side-Effect Gate, Scoped Auto-Allow & Configurable Model Fallback

### Fixed

**Plain** :
- **Single-source-of-truth tool classification & backend `Read Auto` enforcement**: side-effecting tools (`virtual_mouse`, `fetch_url`, `manage_worktree`, `plan_manage`, `request_access`, and unknown tools fail-closed) now require explicit approval under `Read Auto` and `Manual` modes in both the Rust CDP bridge and the extension background worker.
- **Safer Gemini Web permission auto-approval**: Auto-Continue now prioritizes single-use `Allow once` / `Autoriser une fois` over session or `Always allow` prompts, requires tool/refusal context, skips broad page/main fallbacks, and blocks OAuth, Google account/Workspace/Drive/Gmail, and activity prompts.
- **Hardened server imports, Windows CDP approver, passive telemetry & fallback models**: remote unencrypted HTTP MCP URLs are rejected (loopback only), the Windows CDP approver resolves the system PowerShell path explicitly, extension telemetry verifies same-origin messages cleanly, and model fallback accepts configurable chains.

**Technical** :
- `rust/src/tools.rs`, `rust/src/aistudio.rs`, `extensions/aistudio-bridge/{content,background}.js`: added canonical `PURE_READ_TOOLS` / `SIDE_EFFECT_TOOLS` and `is_side_effect_tool()` / `is_idempotent_tool()` in `tools.rs` with an exhaustive test; enforced `check_backend_mode_gate` (`manual` / `read_auto`) in Rust and `background.js` with explicit `userApproved` propagation from `content.js`.
- `extensions/aistudio-bridge/autocontinue.js`: prioritized `Allow once` / `Autoriser une fois` over scoped/durable allow labels, expanded `isNonToolPermissionContext` to block OAuth/Google Workspace/Drive/Gmail/activity prompts, and removed `main`/root fallback scopes in `findAllowButton`.
- `extensions/aistudio-bridge/{protocol,power}.js`, `rust/src/aistudio/windows_cdp.rs`: restricted `normalizeMcpUrl` `http://` to loopback hosts, resolved `windows_powershell_exe()` to `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe` while verifying `auto_approve_cdp_prompt == false` by default, enforced same-origin telemetry and skipped dead MV3 isolated-world `window.fetch` hooks, and added `customChain` support with generic normalized matching in `pickNextFallbackModel`.

## [3.39.1] - 2026-12-14 — AI Studio Bridge Hardening & Gemini Web Stale-Plan Auto-Continue Fix

### Fixed

**Plain** :
- **No more false "Done" on Gemini Web Auto-Continue**: completed plans left over from earlier sessions no longer lock the Auto-Continue pill on `Done`, and negated, conditional, quoted, or interrogative phrases (such as "not done yet" or "once everything is complete") no longer stop continuation prematurely.
- **Safer, more reliable Google AI Studio bridge (CDP & Extension)**: prevented duplicate retries of non-idempotent write/command tools after network errors, blocked partial-name project matching on write operations, expanded `Read Auto` approval checks to cover all side-effect tools (including `virtual_mouse`, `fetch_url`, `manage_worktree`, `plan_manage`, `request_access`, and AI Studio write meta-tools), and redacted secret `/mcp/` tokens across both transports.
- **Fixed AI Studio Power Suite bugs & UX glitches**: enabling Auto-Pilot no longer silently re-enables Dynamic Thinking on tab reload; large media uploads/extractions (up to 48 MB) and interleaved WebSocket Pings no longer drop the CDP bridge; multi-account `/u/N/` prefixes now carry over when opening tabs or launching Swarm from the dashboard; Swarm from the Integrate tab now targets the active project and supports up to 10 tasks; clicking `STOP` cleanly cancels the active execution sequence; collapsible sections stay open across UI refreshes; and Extension mode hides CDP-only meta-tools while preserving clean text file attachments.
- **Fewer false-positive transient retries**: short conversational replies mentioning `429`, `503`, `high demand`, or `something went wrong` without an error banner no longer trigger automatic turn reruns or model switches.

**Technical** :
- `rust/src/harness.rs`, `rust/src/aistudio.rs`, `extensions/aistudio-bridge/autocontinue.js`: exposed `updatedAt` and `updatedAtMs` in `PlanStore::summary_json()`, propagated `planUpdatedAtMs` in Auto-Continue ground truth, tracked `sessionActivitySinceMs` to ignore stale completed plans, and hardened `hasExplicitCompletionCue()` against code fences, quotes, negations, conditionals, and questions.
- `rust/src/aistudio/ws.rs`, `rust/src/aistudio.rs`, `rust/src/ui/actions.rs`: raised `WsReader` frame cap to 72 MB and preserved `frag_buf`/`in_frag` across interleaved RFC 6455 Ping frames; expanded `WRITE_TOOLS` and added `should_retry_mcp_error` + strict exact-match project routing on writes (`resolve_project_id_for_tool`); isolated `persist: false` overrides per tab (`tab_settings_overrides`); read `/u/N/` prefixes from live `self.connections` slots (`active_google_account_prefix`); replaced production `.lock().unwrap()` calls with poison-safe `.unwrap_or_else(|e| e.into_inner())`; aligned UI Swarm task cap to 10.
- `extensions/aistudio-bridge/{protocol,power,background,content}.js`, `interface/modules/integrate.js`: added `CDP_ONLY_META_TOOLS`, `getMetaToolsForTransport`, `sanitizeMcpError`, `shouldRetryMcpError`, and `stripReadFileFormatting`; added `AbortController` timeouts, per-tab `tabSessionSettings`, in-flight reload deferral (`inFlightToolCalls`), and stripped `url`/`sessionId` from page state in `background.js`; separated `AUTOPILOT_TAB_KEY` from `DYN_THINKING_TAB_KEY`, added `execSeq` STOP guard, `MutationObserver` verification for `CDP_ATTACH_FILES`, and `openDetailsKeys` persistence in `content.js`; tightened `detectTransientTurnError` and switched SVG base64 encoding to `TextEncoder` in `power.js`; passed `project` from `integrate.js` on `aistudio-swarm-spawn`.
- `rust/src/aistudio/tests.rs`, `test-aistudio-bridge.js`: added behavioral regression tests covering RFC 6455 Ping fragmentation, strict write classification/retry/routing, per-tab session settings, `/u/N/` account prefix, `PlanStore` `updatedAtMs`, stale-plan Auto-Continue classification, protocol parity, transient-error false positives, and UTF-8 SVG extraction.

## [3.39.0] - 2026-12-14 — Studio Solo/Multi Live Animations, AI Studio Preset Deduplication, Auto-Attach Resilience & Multi-OS CI Hardening

### Fixed

**Plain** :
- **Smooth, reliable live typing animations in Studio Solo & Multi**: fixed duplicate initial events when switching to Multi view, first-edit animations skipped on fresh projects, dropped animations when an idle tile wakes up under the *Active* filter, mid-typing tree/tab redraw interruptions, empty green diff pills while typing, and stale Multi grid geometry after 60 s of inactivity.
- **No more duplicate System Instruction presets in Google AI Studio**: re-injecting instructions now reliably finds and updates existing presets across CDK dialog overlays, `mat-icon` labels, and menu triggers (`aria-haspopup="menu"`) with a single-flight lock, preventing duplicate presets from accumulating.
- **Resilient Auto-Attach for deleted temporary files**: if a queued file or capture is deleted before attachment, rebound-mcp now prunes it automatically and acknowledges the missing file cleanly without tripping Auto-Continue OFF.
- **Gemini Web Draft protection over MCP Busy**: when you have a draft message or file attachment in Gemini Web while a tool call is finishing, Auto-Continue now prioritizes `Draft` over `Busy` and scans the wider composer container so your draft is never interrupted.
- **Clear sandbox errors & clean plugin discovery**: missing sandbox CLI binaries (e.g., Docker not installed on macOS) now report a clear, actionable `Sandbox` error instead of a raw OS error, and Claude plugin discovery skips disabled plugins and temporary cache folders.
- **Green multi-OS CI (Windows, Linux, macOS)**: resolved non-Windows Rust compiler warnings (`-D warnings`) and hardened Linux headless-browser E2E flags.

**Technical** :
- `interface/app.js`, `interface/app.css`, `test-ui-browser.js`: eliminated duplicate SSE + polling initial ingestion in `ouvrirOnglet`/`basculerVueMulti`/`majMultiInstances`, deduplicated Multi scene events via `e.seq > prevSeq` with a `sceneSeen` flag, deferred `lancerAnimationsMultiEnAttente()` until after `rendreGrilleMulti(false)` (preserving `animQueue` on Active-filter wake-up), guarded tree/tab redraws with `majTuileMulti(st, false, fromAnim)` + `finally` flush, reset empty-state Multi grid geometry with 60 s expiry and initial `e.ts`, added `.en-frappe .diff-seg-add:empty { display: none; }`, and expanded CDP browser E2E checks (`3b`, `4`, `4a`, `4a2`, `4b`, `4c`).
- `extensions/aistudio-bridge/{content,protocol}.js`, `test-aistudio-bridge.js`: hardened AI Studio System Instruction preset idempotency across CDK dialog overlays, `mat-icon` labels, `aria-haspopup="menu"` triggers, same-name in-place updates without creating duplicates, and a single-flight injection lock.
- `rust/src/{mcp,server,aistudio}.rs`, `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: added `SessionHub::list_existing_pending_attachments` to prune missing files before `/api/dashboard`, removed duplicate `No files could be prepared for attachment` wrapping in `READ_PROJECT_FILES_FOR_ATTACH`, added `isPermanentMissingAttachmentError` auto-ack in `autocontinue.js`, prioritized `Draft` before `mcp_busy`, and widened `findComposerZone` / `hasComposerAttachment`.
- `rust/src/{jobs,server,hooks,skills,mcp_hub,virtual_mouse}.rs`, `rust/src/aistudio/windows_cdp.rs`: added `format_sandbox_spawn_error` + OS-independent unit test `missing_sandbox_binary_returns_explicit_sandbox_error`, respected `enabledPlugins` and filtered hidden/`temp_git_*` cache entries across `hooks.rs`/`skills.rs`/`mcp_hub.rs`, silenced non-Windows `-D warnings`, and hardened Linux headless Chromium launch flags (`XDG_CONFIG_HOME`, `--no-sandbox`, `--disable-dev-shm-usage`).

## [3.38.1] - 2026-12-13 — Hotfix Dashboard Startup Crash & Real Headless-Browser UI Gate

### Fixed

**Plain** :
- **Fixed blank or broken dashboard on launch**: resolved a startup script error introduced in the previous release that stopped the interface from loading translations, active projects, and tab buttons.
- **Fixed direct tab links on startup**: opening directly on the Integrate or Credits views now renders properly translated content without stalling.

**Technical** :
- `interface/app.js`, `interface/modules/integrate.js`: moved initial `ouvrirOnglet(URL_TAB || ongletActuel || 'lancer', false)` into the startup IIFE (after all top-level `let`/`const` initializations, preventing TDZ crashes on `multiSseSource`, `_integrerModPromise`, `ANIME`, and `STATIC_SETTINGS_CARDS`), hoisted `multiSse*`/`_integrerModPromise`/`ANIME`, gated pre-i18n `rendrePanneauIntegrer()` until `TEXTES` loads + re-rendered after `sonder()`, and added `_integrerRenderSeq` stale-fetch guard in `integrate.js`.

### Added

**Plain** :
- **Automated real-browser interface verification**: every release now boots the standalone app in a real headless browser across all tabs, live edits, and Multi-Project streaming to block broken builds before publishing.

**Technical** :
- `test-ui-browser.js`, `.github/workflows/ci.yml`, `publish.json`: added zero-dependency CDP browser E2E suite exercising standalone embedded assets (`include_bytes!`), 6 deep-link boots, live MCP `edit_file` intra-line diff (`diff-seg-add`), Studio Multi SSE, lazy `/modules/integrate.js` 4-subtab rendering, Settings, Projects, Command Palette, and zero-error assertions.

## [3.38.0] - 2026-12-13 — Rust-Offloaded Studio Engine (Intra-Line Diff, Incremental Tree, Multi SSE), Lazy ES Modules, Modular Architecture & AI Studio Turn-Limit Wrap-Up

### Added, Changed & Fixed

**Plain** :
- **Faster, lighter Studio UI with zero visual regressions**: intra-line diff highlighting, syntax highlighting, and project file-tree updates now run natively in Rust, while Multi-Project Studio switches from repeated per-project polling to a single aggregated Server-Sent Events stream (`/api/events?scope=multi` + `/api/multi-sync`), cutting idle wakeups and WebView2 CPU/RAM usage without altering any animation or theme.
- **Faster dashboard startup via lazy-loaded secondary tabs**: the Integrate tab is now loaded on demand as a native browser module only when opened, keeping initial dashboard startup lean.
- **Automatic AI Studio wrap-up on configured turn limits**: when a session reaches your configured turn cap (`25`/`50`/…), Google AI Studio now automatically sends a clear handoff wrap-up notice (matching Gemini Web and other clients) with `NEXT_SESSION.md` / `plan_manage` / `[REBOUND_DONE]` guidance and propagates notices in Native Function Calling.
- **Cleaner Studio Multi plan bar & modular backend**: hid the solo plan pill in Multi view (where each tile already shows its own plan progress), fixed idle plan pills triggering button spinner/pointer locks, unified Solo/Multi editor helpers, and organized the backend into smaller focused modules.

**Technical** :
- `rust/src/scene.rs`, `rust/src/server.rs`, `interface/app.js`, `test-aistudio-bridge.js`: ported `diff_intra_line()`, `mark_html_ranges()`, and `enrich_pre_ops_intra()` into `pre_render_event()` (emitting `intra: true` and marked `hm` while preserving raw `h`), added `htmlLigneDiff()` and `_intraDone` short-circuit in `app.js` with `pre=0` fallback intact, and added `TreeCache` (`TREE_CACHE_TTL = 20s`, incremental `apply_tree_event()` on `ecrit`, invalidation on `cmd`/`switch_project`) wired into `GET /api/scene?arbre=1`.
- `rust/src/ui.rs`, `rust/src/ui/backup_widgets.rs`, `rust/src/ui/tests.rs`, `rust/tests/ui_server.rs`, `interface/app.js`: added `GET /api/multi-sync` (`mode=full|activity`, parallelized via `futures_util::future::join_all`), extended `GET /api/events?scope=multi` with adaptive cadence and delta suppression, and wired `syncFluxMultiSSE()` / `appliquerPayloadMulti()` in `app.js`.
- `interface/modules/integrate.js`, `interface/app.js`, `rust/src/ui.rs`, `publish.json`, `test-scene.js`: extracted `rendrePanneauIntegrer` into a lazy-loaded native ES module embedded via `include_bytes!` and served at `/modules/integrate.js`.
- `rust/src/aistudio/{ws,discovery,formatting,context_media}.rs`, `rust/src/ui/{actions,tray_alerts,funnel_health,security_http,backup_widgets,film,prefs_snippets}.rs`, `interface/{app.js,app.css}`: extracted 11 focused Rust submodules (~5,900 lines moved out of `aistudio.rs` and `ui.rs`), unified `appliquerStatsDiffEl()`/`construireLigneDiffEl()`/`construireFragmentCodeLignes()`, hid `#live-plan-wrap` in Multi view, and replaced `.en-cours` with `.plan-actif` on `#live-plan-pill`.
- `extensions/aistudio-bridge/{protocol.js,content.js}`, `test-aistudio-bridge.js`: updated `buildTurnLimitWrapUpNotice()` and `buildSessionQuotaWrapUpNotice()` (`turns_X_of_Y`), added automatic wrap-up dispatch with `turnLimitWrapUpSent` anti-loop lock, Native FC `rebound_notice` propagation, and `getLiveAiStudioStateMeta(1)` turn alignment.

## [3.37.0] - 2026-12-12 — 100% Canonical Rust Runtime & Test Suites, Zero Linux libxdo Dependency, Gemini Web Draft Fix & Modular Cleanup

### Changed & Fixed

**Plain** :
- **100% canonical Rust runtime**: retired the legacy Node.js server and duplicate PowerShell server/supervisor scripts in favor of the single compiled Rust binary, with all automated test suites running natively.
- **Clean Linux binaries with zero `libxdo` dependency**: dropped the unused `libxdo.so.3` dynamic link from `tray-icon` on Linux and added an `ldd` release guard so Linux builds run out of the box on minimal distributions.
- **No more false `Draft` pauses on Gemini Web**: Auto-Continue now ignores empty Angular attachment shells, residual `<input type="file">` elements from previous turns, and tiny SVG icons so it no longer freezes when your composer is actually empty.
- **Cleaner modular codebase**: split large backend files into focused submodules, excluded linked Git worktrees from file search tools, and clarified multi-repo Git error messages.

**Technical** :
- `rust/tests/{common/mod.rs,repo_guards.rs,mcp_core.rs,mcp_security_git.rs,scene_server.rs,mcp_icons_and_stress.rs,ui_server.rs,harness_and_worktrees.rs}`, `rust/src/supervisor.rs`: migrated all architecture/i18n/version static guards and E2E/unit server tests to `cargo test`; switched CI, `publish.json`, and local rebuild scripts to Rust-only server execution (keeping Node.js strictly for browser JS tests `test-scene.js` and `test-aistudio-bridge.js`).
- `rust/Cargo.toml`, `rust/Cargo.lock`, `.github/workflows/{ci,release}.yml`: switched to `tray-icon = { version = "0.21", default-features = false }`, removed `libxdo-dev` from CI/release workflows, and added an `ldd` check in `release.yml`.
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: hardened `hasComposerAttachment()` to ignore zero-height/empty Angular shells, stale `<input type="file">` nodes, and `<24px` SVG icons.
- `rust/src/aistudio/{prefs,windows_cdp,tests}.rs`, `rust/src/ui/{updates,permanents,tests}.rs`, `rust/src/tools.rs`: extracted focused submodules from `aistudio.rs` and `ui.rs`, excluded linked Git worktrees in `find_files`/`search_files`, and improved `resolve_git_repo` multi-repo error messages.

## [3.36.0] - 2026-12-12 — Reliable Windows CDP Auto-Approver, Gemini Web Draft/Double-Send Guard, Autonomous Worktrees & Zero-Shift Studio UI

### Added & Fixed

**Plain** :
- **Reliable Windows Chrome/Brave "Allow remote debugging?" auto-approval**: fixed the auto-approver failing on unfocused Chrome dialogs and stacking repeated prompts. It now focuses the **Allow** button (restoring your active window right after), retries until the modal actually closes, cancels hanging handshakes cleanly, and stops polling once your browsers are connected.
- **Gemini Web Auto-Continue draft & double-send protection**: Auto-Continue no longer hijacks images or files sitting in your composer draft (shows a `Draft` pause state instead), waits when a user message has no reply yet, prevents duplicate prompt sends, and strictly separates Stop and Send buttons.
- **Autonomous Git worktrees & peer session visibility**: agents can now manage isolated Git worktrees directly (`manage_worktree`) and see active peer sessions cleanly, paired with a redesigned 2-card Session drawer (Git Worktree, Call Budget, Manual/Smart/Session modes) and a single version/update popover.
- **Zero-layout-shift Studio UI & lower RAM/CPU usage**: stabilized topbar buttons with hysteresis, positioned status dots and icon spinners without shifting adjacent controls, kept hunk navigation buttons in place, and reduced dashboard polling overhead with cached translations and lightweight `/api/mcp?lite=1` snapshots.

**Technical** :
- `rust/src/aistudio.rs`: fixed PowerShell depth increment precedence `($d+1)` in `build_windows_cdp_approver_script()`, added keyboard focus (`SetFocus()` + `SetForegroundWindow` fallback) before `InvokePattern.Invoke()`, modal-close verification retry loop, previous foreground window restoration, `StopSignal` (`AtomicBool` + `Notify`) to cancel hanging WebSocket handshakes immediately, atomic slot reservation in `attach_endpoint_slot()`, and `all_wanted_browsers_have_active_slots()` gating in `ensure_auto_link_watcher()`.
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: added `findComposerZone()`/`hasComposerAttachment()` (`composer_attachment` state / `Draft` pill, `allowAttachments` guard), `findUserTurns()`/`findModelTurns()` + `isSendConsumed()` grace window in `submitPrompt()`, `hasPendingUnansweredUserTurn()` (`awaiting_response`), strict `isStopLike` isolation in `findStopButton()`/`findSendButton()`, and cross-world takeover lock (`reboundAcOwner`/`reboundAcHasCdp` written before dispatch).
- `rust/src/{ui,native_ui,scene,worktree,mcp,tools}.rs`, `interface/{index.html,app.js,app.css,textes.json}`: added `OnceLock` text cache, `/api/mcp?lite=1`, `manage_worktree`, `peer_sessions_summary`, unified `#brand-version` popover, 2-card Session drawer, topbar hysteresis in `ajusterModeInstancesBarre()`, absolute `.seance-btn-dot`/`.multi-alert-dot`, centered `button.mini-ico.en-cours` spinner, stable disabled `↑`/`↓` hunk buttons, and stabilized `tilePlan`.

## [3.35.3] - 2026-12-12 — Human-Locked Turn Limits, Full AI Studio Playground Controls & Clean Anti-Overflow Studio UI

### Fixed

**Plain** :
- **Turn limit & mode locked to user control**: AI agents in Google AI Studio can no longer overwrite your turn cap, execution mode, or wrap-up settings, and temporary tuning stays session-only.
- **Complete Google AI Studio Playground controls**: added Long Decode output length up to 1M tokens, search source, safety settings, JSON schema edit, turn append/edit/delete, code export, title edit, YouTube links, reset, Make app, and direct navigation.
- **Stable, clutter-free Studio & AI Studio interface**: shortened session badges so filenames stay readable, prevented clipped Undo buttons, moved the minimap out of the timeline bar, added overflow menus, and froze the AI Studio pill while open or hovered.
- **Voluntary Stop detection & clean file tree**: pausing generation keeps Auto-Continue paused until your next message, waits properly during tool handshakes, and removes phantom directory headers from the file tree.

**Technical** :
- `extensions/aistudio-bridge/{protocol.js,power.js,content.js,background.js,autocontinue.js,manifest.json,README.md}`, `rust/src/aistudio.rs`, `test-aistudio-bridge.js`: blocked `maxConsecutiveTurns`/`mode`/`autoWrapUp*` in `aistudio_set_settings` with `persist: false` (honored in both Rust CDP and `background.js`), added `long_decode` (`1048576`) clamping, `searchSource`, `safetySettings` (`setSafetySettingsDom`), `Edit JSON schema` aria-label match, `append_turn`/`delete_turn`/`edit_turn`/`reset_settings`/`get_code`/`make_app`/`set_title`/`attach_youtube`/`open_tools_menu`, extended `build_aistudio_surface_url` (`history`, `my_apps`, `gallery`, `dashboard`), stabilized `positionWrapAboveChatBar()` (`drawerOpen || wrapHovered` + 6px deadband + `drawer.scrollTop` retention), added `isManualStopBannerText()`/`pauseAfterManualStop()`/`isMcpConnectingText()`, and added unit tests.
- `interface/{index.html,app.js,app.css,textes.json}`, `rust/src/tools.rs`: added `badgeSessionCourt()` + `.sess-tag`/`.ed-tab-sess` max-width ellipsis, fixed `.chg-item-info`/`.insp-chg-bar` Undo clipping, changed `.studio-map` to relative flow above Studio so it never overlaps `.studio-timeline`, removed `cyclerSpanColMulti`/`cyclerSpanRowMulti`, added `creerMenuOverflow()` / `.ui-more-wrap` (`@container edbar max-width: 760px`), and fixed `parse_listed_entries()` to ignore `Directory:` headers and parse `[DIR]`/`[FILE]` tags.

## [3.35.2] - 2026-12-11 — Gemini Web Rate-Limit Pause, Auto-Attach Hardening & Session Stability

### Fixed

**Plain** :
- **Automatic pause on Gemini Web usage limit (`Limit reached · Resets at HH:MM`)**: Auto-Continue now detects Gemini Web quota banners above the composer (English & French, absolute clock or relative duration) and automatically pauses until the reset time (with a live `Limit HH:MM` badge in the pill and an instant auto-resume if the banner disappears early, e.g. after switching models) instead of repeatedly sending continuation prompts against a blocked quota.
- **French language detection for auto-continue prompts**: broadened French vocabulary matching (`termines`, `etapes`, `recapitulatif`, `validee`, `fusion`, etc.) so French sessions no longer receive English `Continue (auto-continue #N)` prompts.
- **Reliable Gemini Web Auto-Attach retries**: when an image/file upload fails on a turn, Rebound Auto no longer marks the turn or queued attachment IDs as consumed — it retries once and stops with an explicit error instead of sending a blind `Continue` prompt without the requested images.
- **No more `[rebound-mcp session context]` spam on reconnects**: deduplicated session-context injection atomically per client (15-minute window, reset on project switch) so stateless reconnects and parallel tool calls no longer re-append 8-10 KB of project rules to every tool response.
- **Disk-backed `plan_manage` persistence**: session plans are now persisted atomically to `<hist_dir>/plans.json` per project so they survive reconnects and server restarts.
- **Windows hook timeouts & UTF-8 output**: raised `PreToolUse` default timeout from 5 s to 15 s (cap 30 s; `PostToolUse` 10 s; `SessionStart`/`UserPromptSubmit` 8 s) and set `PYTHONUTF8=1` + `PYTHONIOENCODING=utf-8` on spawned hooks to prevent Windows mojibake.
- **No more stuck "EN COURS" / ghost active calls after client disconnects or Windows pipe inheritance**: added an RAII `ActiveCallGuard` (`Drop`) around MCP tool calls so cancelled/disconnected HTTP requests never leak ghost `execute_command` entries in `active_calls` / Studio Terminal for hours, and bounded post-exit stdout/stderr pipe draining to 2 s in `jobs.rs` so inherited Windows grandchild handles cannot keep finished jobs stuck in `running`.

**Technical** :
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: added `parseRateLimitBanner()`, `formatCountdownCompact()`, and Gemini Web `detectRateLimit(doc)` (scoped to composer/global banners outside conversation turns), excluded rate-limit banners from `isTransientErrorText()`, added `wait_rate_limit` gating in `classifyTurnState()` and `actAfterSettle()`, added early-clear check in `evaluatePage()`, `Limit HH:MM` pill/drawer countdown rendering, broadened `isFrench` regex in `buildContinuationPrompt()`, gated `attachedTurnKeys`/`consumedAttachmentIds`/`ACK_PENDING_ATTACHMENTS` on upload success with 1 retry before stopping (`attachFailCounts`), and added unit tests.
- `rust/src/{mcp.rs,jobs.rs,harness.rs,server.rs,tools.rs,hooks.rs}`: added `ActiveCallGuard` RAII cleanup on future drop, bounded post-exit pipe drain (`2 s`) in `attach_child_to_manager()`, added `SessionHub::claim_context_injection()` + `last_context_injected_by_client` + `reset_context_injection_cache()`, added `PlanStore::load_for_project()` / `save()` / `switch_project()` backed by `plans.json`, wired `switch_project()` in `server.rs` & `tools.rs`, increased hook timeouts and added `PYTHONUTF8=1`/`PYTHONIOENCODING=utf-8` in `spawn_shell_hook()`.

## [3.35.1] - 2026-12-11 — Windows CDP Auto-Approver Infobar Fix & AI Studio Click/Preset Hardening

### Fixed

**Plain** :
- **Automatic approval of Chrome/Brave "Allow remote debugging?" dialog**: fixed the Windows UI Automation auto-approver getting stuck on Chrome's *"Chrome is being controlled by automated test software"* top infobar (which shares the exact *"Turn off in settings"* button label with the remote-debugging modal) and timing out while traversing web page DOM trees. The approver now skips web documents and infobars, evaluates all candidate dialogs in ~230 ms, and terminates its helper process cleanly as soon as the WebSocket handshake completes.
- **Strict preset project selection & reliable AI Studio clicks**: prevented silent fallback to other active projects when a checked project is temporarily offline (showing an explicit toast instead), sorted injected project sections deterministically, kept the saved-instructions dropdown open when chaining directly to **+ Create new instruction**, and hardened `humanClick()` / CDP pointer clicks against false occlusion checks and redundant scrolling.

**Technical** :
- `rust/src/aistudio.rs`: rewrote `build_windows_cdp_approver_script()` to use `TreeWalker::ControlViewWalker` skipping `ControlType::Document`, `ConfirmInfoBarWithNormalLabel`, and `InfoBarContainerView`, inspecting all candidate anchors, logging `TIMEOUT:<wins>`, and wrapping the PowerShell process in a `CdpApproverGuard` (`Drop` kills and reaps the child). Added `buttons` and `pointerType: "mouse"` to `CDP_CLICK_POINT`.
- `extensions/aistudio-bridge/{content.js,protocol.js,power.js}`, `test-aistudio-bridge.js`: removed silent `selectedProjectIds = null` fallback in `syncSelectedProjects()`, sorted projects canonically in `buildSystemInstructions()`, added `keepOpenIfMissing` in `selectSavedInstructionByName()` for `clickCreateNewInstruction()`, hardened `humanClick()` (`isInteractiveWrapperFor()`, `findExposedElementPoint()`, pointer fallback), routed panel/Run clicks through `clickAiElement()`, and added unit tests.

## [3.35.0] - 2026-12-10 — Gemini Web Auto-Attach (MCP Media Queue + [REBOUND_ATTACH]) & Media Extraction ([REBOUND_EXTRACT])

### Added & Fixed

**Plain** :
- **Automatic file & screenshot attachment on Gemini Web**: web AI clients that ignore base64 images returned over MCP (such as Gemini Web) can now truly see local project images, PDFs, audio, video, and `virtual_mouse` / external MCP captures automatically while Auto mode is enabled. Whenever `read_file`, `virtual_mouse(action="screenshot")`, or `ext_call` returns multimodal media, `rebound-mcp` queues it per server and Auto uploads it directly into the Gemini Web chat composer (or on explicit `[REBOUND_ATTACH: file.png, @latest-capture]` directives) via native CDP `DOM.setFileInputFiles` with automatic paste/drag-and-drop fallback, loop protection, and per-tab project isolation.
- **Generated media extraction on Gemini Web**: Auto now recognizes `[REBOUND_EXTRACT]` / `[REBOUND_EXTRACT: folder/name.png]` (and adds a 1-click **Extract media** button in the Gemini Web drawer) to pull generated images, SVGs, audio, and video from the latest Gemini Web response directly into the connected project folder with full path confinement, write-rule enforcement, and `undo_change` history support.
- **Multi-Studio header & topbar layout polish**: hid the wide `"Idle"` / `"En attente"` pill in Multi-Studio tile headers when idle (keeping the status dot tooltip and showing the pill only during live activity or errors), fixed the `🗺 1/4` plan pill overlapping the project name/port via strict `overflow: hidden` + responsive port/progress compaction on narrow tiles, and moved the `Solo | Multi` switch outside the scrollable `.studio-topbar-gauche` container so `"Multi"` is never clipped.

**Technical** :
- `rust/src/{mcp.rs,tools.rs,virtual_mouse.rs,mcp_hub.rs,server.rs}`: added `PendingAttachment` queue in `SessionHub` (15-min TTL, deduplicated, capped at 16) with `enqueue_attachment`, `list_pending_attachments`, and `ack_pending_attachments`; auto-enqueued multimodal outputs from `read_file`, `virtual_mouse(screenshot)`, and `ext_call`; exposed `pendingAttachments` in `GET /api/dashboard` and added admin endpoint `POST /api/attachments/ack`.
- `rust/src/aistudio.rs`: relayed per-server `pendingAttachments` in `fetch_autocontinue_ground_truth`, added `resolve_capture_attachment_paths` / `read_capture_files_for_attachment` strictly confined to `captures_dir()`, extended `CDP_ATTACH_FILES` and `READ_PROJECT_FILES_FOR_ATTACH` with `capturePaths`, and added `ACK_PENDING_ATTACHMENTS`.
- `extensions/aistudio-bridge/autocontinue.js`, `test-aistudio-bridge.js`: added `parseAttachDirectives`, `parseExtractDirectives`, `collectPendingAttachments`, `extractMediaFromTurnDom`, hybrid CDP + `DataTransfer` (`paste`/`drop`/`file-input`) `attachFiles`, auto-attach toggle + **Extract media** button in the Gemini Web cockpit, loop guards (`consumedAttachmentIds`, `attachedTurnKeys`, `extractedTurnKeys`), and full JS + Rust unit tests.

## [3.34.1] - 2026-12-10 — SuperMatt Hardening, AI Studio Click/Overlay Fix, Multi-Studio Capture Fix & Architecture Cleanup

### Added & Fixed

**Plain** :
- **Reliable mode & profile clicks on AI Studio and Gemini Web + pill anchored above the AI Studio chat bar**: fixed surface clicks accidentally hitting the floating Rebound pill/drawer instead of the underlying control (automated CDP clicks now temporarily make Rebound overlays click-through and fall back directly to the target DOM control if occluded), replaced flaky native `<select>` mode dropdowns with instant segmented buttons (`Full Auto` / `Read Auto` / `Manual` on AI Studio; `Until done` / `Cues only` and `General` / `Dev / Code` on Gemini Web), prevented live timer ticks from wiping open drawers, and anchored the AI Studio Rebound pill directly above the chat input bar instead of covering the bottom-right corner.
- **Multi-Studio capture preview & Solo/Multi badge parity**: fixed broken capture image previews in Multi view (`/api/scene-capture`), properly cleared stale captures when HTML previews refresh, and unified Solo/Multi editor mode badges and hunk navigation so both views render identical localized styles.
- **Security, undoable media saves & Rust architecture cleanup**: enforced project `blocked_paths` / `read_only_files` rules and pre-create symlink confinement on AI Studio file attachments and media saves, recorded `aistudio_extract_media` outputs in `undo_change` history without overwriting after 999 collisions, unified MIME tables (`config.rs`) and `BridgeSettings`/`AiStudioPrefs` into single sources of truth, broke the `sandbox <-> ui` dependency cycle, and resolved all Rust `clippy` correctness/suspicious/perf warnings.

**Technical** :
- `extensions/aistudio-bridge/{power.js,content.js,autocontinue.js,background.js}`: added `withReboundHostsPassthrough()` + `isElementExposedAtPoint()` in `humanClick()`/`humanScroll()`, CSS `:host([data-rebound-passthrough="1"])` passthrough, `positionWrapAboveChatBar()` dynamic anchoring above `ms-prompt-input-wrapper`, segmented `.seg-modes` controls replacing native `<select>` mode dropdowns, `renderPill()` non-destructive timer updates, `activeMediaTask.saving` re-entrancy guard, `labelRegex` row scoping in `setSelectSettingDom()`, and `TextEncoder` + full MIME mapping in `background.js`.
- `interface/app.js`: fixed Multi tile capture URL (`/api/scene-capture?name=...&port=...`), reset `st.apercuCapture` on HTML updates, extracted shared `appliquerBadgeModeEditeur()` and `collecterHunksEditeur()` helpers for Solo/Multi parity, and reset `code.dataset.hunkIdx` per file.
- `rust/src/{config.rs,supervisor.rs,sandbox.rs,ui.rs,tools.rs,mcp.rs,aistudio.rs,scene.rs,updater.rs,platform.rs}`: centralized MIME helpers in `config.rs`, moved `list_running_instances()` to `supervisor.rs` (breaking `sandbox <-> ui` cycle), unified `BridgeSettings(AiStudioPrefs)`, enforced `assert_read_allowed`/`assert_write_allowed`/`realpath_or_ancestor` + `Component::ParentDir` + `history::record_change()` in `aistudio.rs`, fixed `clippy::never_loop`, `suspicious_open_options`, `large_enum_variant`, `drain_collect`, `collapsible_str_replace`, `cloned_ref_to_slice_refs`, and added unit tests in Rust and `test-aistudio-bridge.js`.

## [3.34.0] - 2026-12-10 — AI Studio 2026 Overhaul, Auto-Retry Transient Errors, Bidirectional Media & Studio Solo/Multi Live Parity

### Added & Fixed

**Plain** :
- **Automatic recovery on transient AI Studio errors (*"Model isn't available right now"*, `429` quota, internal errors)**: when Google AI Studio returns a transient availability or rate-limit error, `rebound-mcp` now detects it automatically, displays a live countdown in the Rebound pill and drawer (with 1-click **Retry now** / **Cancel**), clicks the turn's Rerun button with exponential backoff, and falls back across safe non-`Paid` models (`Gemini 4 Neon` → `Gemini 4 Hydrogen` → `Gemini 3.8 Flash`) on quota errors or repeated failures.
- **2026 Models, Prefix-Cache Protection & Auto Max Output**: updated built-in profiles and controls for `Gemini 4 Neon` / `Hydrogen` (`xhigh` thinking), `Gemini 3.8 Flash`, `Nano Banana 3` (`image_gen` profile), `Gemini 3.8 Flash TTS` (`/generate-speech`), `Lyria 3.5`, `Omni 1.2 Flash`, and Managed Agents (`/agent-dashboard`). `autoMaxOutput` is ON by default (sets Output length to max and automatically resumes truncated `MAX_TOKENS` turns), while mid-session `dynamicThinking` is now opt-in (`false` by default) so Gemini 4's implicit 95% prefix cache is never invalidated mid-session.
- **Native CDP File Upload, Office Documents & Bidirectional Media Extraction/Generation**: `aistudio_attach_files` now uses native CDP `DOM.setFileInputFiles` (zero base64 overhead, up to 64 MB, supporting `.docx`/`.pptx`/`.xlsx`/OpenDocument alongside images, video, audio, and PDFs) with smart `mediaResolution` selection; new **`aistudio_extract_media`** and **`aistudio_generate_media`** tools (plus **Save Media** button) extract generated PNG/JPEG/SVG/WAV/MP3/MP4 assets directly into the local project folder. All spawned tabs preserve `/u/N/` Google multi-account prefixes and `?model=` query parameters.
- **Studio Solo/Multi Parity, Layout Icons & Live Feedback**: replaced `"Columns"` / `"Rows"` text labels in Multi view with clean SVG icons, brought full Solo parity to every Multi tile (live editor progress bar, `READ`/`EDIT` action badge, `↑`/`↓` hunk navigation, copy path, open in system editor, `+`/`-` tree expand/collapse, and live capture image previews), and added real-time shimmer progress bars, elapsed turn timers (`#live-chrono` and per-tile status), and live plan progress (`Plan X/Y`).

**Technical** :
- `extensions/aistudio-bridge/{protocol.js,power.js,content.js,background.js,manifest.json,autocontinue.js,README.md}`: added `detectTransientTurnError()`, `findTurnRerunButton()`, `pickNextFallbackModel()`, `runTransientErrorRecovery()`, `bgSleep()` unthrottled sleep, `!document.hidden` + `devicePixelRatio` virtual cursor guards, `aistudio_extract_media` / `aistudio_generate_media`, `extractGeneratedMediaFromTurnDom()`, `branchFromTurnDom()`, `compactOldTurnsInDom()`, `setStructuredOutputSchemaDom()`, `setSelectSettingDom()`, `autoMaxOutput` + `MAX_TOKENS` auto-resume, fixed multi-project `toGeminiFunctionDeclarations()` schema injection, fixed `deliverPendingSeedPrompt()` lock timing, scoped `SET_CHAT_TITLE` by project, and added `telemetry-main.js` hot-reload injection.
- `rust/src/{aistudio.rs,tools.rs,mcp.rs,build.rs}`: added `PerMonitorV2` DPI awareness in `build.rs`, Office/OpenDocument MIME support in `tools.rs`/`mcp.rs`, persisted `autoWrapUpEnabled`/`autoWrapUpPct`/`autoMaxOutput`/`autoRetryErrors` + `dynamic_thinking: false`, added `extract_google_account_prefix()` + `build_aistudio_surface_url()`, `CDP_ATTACH_FILES` (`DOM.setFileInputFiles`), `SAVE_GENERATED_MEDIA`, `SPAWN_MEDIA_WORKER`, `swarm_workers` cleanup on `Target.detachedFromTarget`, and removed dead handlers in `handle_ui_msg_for_tab`.
- `interface/{index.html,app.js,app.css,textes.json}`, `test-aistudio-bridge.js`: added SVG layout icons in `#studio-multi-controls`, Solo/Multi tile parity (progress bar, hunk buttons, copy path, open in OS, tree expand/collapse, capture image preview), live elapsed timers, shimmer progress strips, `#live-plan-pill`, new AI Studio presets/surfaces in Dashboard, and unit tests in Node and Rust.

## [3.33.4] - 2026-12-10 — Studio Agents Dropdown Fix, Single-Session Cleanup, Stacked Narrow Studio & Monotonic Topbar

### Added & Fixed

**Plain** :
- **Fixed broken Agents dropdown & removed agent chrome in single-session mode**: the Studio "Agents" menu now opens cleanly above all panes instead of being clipped by the toolbar scroll container, idle SSE reconnects from the same client collapse into a single session, and all multi-agent indicators (topbar pill, dropdown, and inline session tags) stay completely hidden whenever only one session is active.
- **Compact animated sessions badge**: when multiple sessions are active, the wide multi-dot topbar pill is replaced by a compact pill showing a spinning gear icon and the session count.
- **Narrow Studio keeps visible stacked sections**: resizing Studio Solo horizontally no longer forces an automatic switch to single-pane tabs; active panes now stack cleanly in a column like Multi view.
- **Smooth topbar compaction without project-name bounce**: when narrowing the window, `Ctrl+K` compacts and hides first (before clipping on the right), followed by the brand title, `funnel` label, and tab labels, keeping the active project name intact until last resort.

**Technical** :
- `rust/src/mcp.rs`: updated `visible_sessions_ranked()` so only truly concurrent active sessions (`active > 0`) bypass deduplication while idle SSE reconnects from the same client collapse into one entry; added unit test coverage.
- `interface/app.js`, `interface/app.css`: switched `.sessions-menu-pop` to `position: fixed` anchored via `positionnerPopover()`, gated `#barre-agents-pill`, `badgeSessionHtml()`, and `sess-tag` on `sessionMetaMap.size >= 2`, replaced topbar dots with animated SVG `.barre-agents-gear` + `.barre-agents-count` (respecting `prefers-reduced-motion`), replaced auto-tab switching with `body.studio-layout-stack`, and refactored `ajusterModeInstancesBarre()` to a strict monotonic priority order (`compact-palette-kbd` → `compact-palette` → `compact-titre` → `compact-funnel` → `compact-tabs` → `compact-proj`).

## [3.33.3] - 2026-12-10 — Optional Auto-Clean Root Funnel & Adversarial Tunnel/Network Hardening

### Added & Fixed

**Plain** :
- **Optional auto-clean for blocking root `/` Tailscale Funnel routes**: by default, `rebound-mcp` keeps showing the 1-click red banner and Doctor cleanup button without silently deleting another app's Tailscale rule. Users who want zero-touch cleanup can now enable **Auto-clean blocking root / Funnel route** in Settings > Connection & Tunnel, which automatically removes an unrelated blocking `/` route after 2 consecutive detections.
- **Safer network, boot, and tunnel recovery**: fixed an uptime crash when launching within 60 s of PC boot, tightened Funnel route probes so missing routes (`404`) or captive portals (`302`) trigger real repair, ignored dormant virtual adapters (Tailscale/Docker/WSL) when truly offline while adding IPv6 + DoH `AAAA` fallback, serialized Cloudflare restarts so old tunnel processes never leak, prevented false-positive root `/` alerts during general outages or non-443 Tailscale Serve entries, avoided duplicate slow-tool replays on `HTTP 504` in the browser extension, and kept Linux/macOS CI warning-free under `-D warnings`.

**Technical** :
- `rust/src/platform.rs`: added `#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]` on Windows-only helpers for Linux/macOS `-D warnings` CI, replaced `vec![0u8]` cast in `network_fingerprint()` with `u32`-aligned bounded `MIB_IPADDRTABLE` parsing, added IPv6 UDP egress probe + ULA/link-local filtering, and dropped local virtual-adapter fallback from `has_route`.
- `rust/src/tunnel.rs`: added `.redirect(Policy::none())` on `probe_http_client_for_host()`, DoH `AAAA` fallback in `resolve_public_funnel_ip()`, strict `:443` + `AllowFunnel` check in `parse_root_funnel_proxy_json()`, `RootWellKnownProbe` + `probe_root_well_known_status()`, strict `2xx` + `image/*` validation in `is_valid_favicon_probe_response()` / `probe_public_funnel_route()`, and Cloudflare `kill_on_drop(true)` + generation counter in `TunnelState` / `stop_tunnel()` / `start_tunnel()`.
- `rust/src/server.rs`, `rust/src/ui.rs`, `rust/src/sandbox.rs`, `interface/textes.json`, `extensions/aistudio-bridge/background.js`, `test-rust.js`: replaced `Instant::now() - Duration` subtractions with `Option<Instant>`, serialized Cloudflare restarts via `tunnel_refresh_lock` (and avoided redundant UI/server dual restarts), added `autoCleanDeadRootFunnel` global setting + 2-strike streak + general-outage guard, removed `HTTP 504` auto-replay in `callProjectTool()`, and added E2E settings test coverage.

## [3.33.2] - 2026-12-10 — All-Route Public Funnel Watchdog, Live Public Doctor & RFC 9728 / Zero-Warning CI

### Added & Fixed

**Plain** :
- **All active Funnel project routes monitored & repaired automatically**: instead of probing only the first project, `rebound-mcp` now checks every active Tailscale Funnel project route in parallel over the real public ingress IP and repairs only unreachable routes without disturbing healthy ones (falling back to a full reconnect if all routes drop).
- **Live public Funnel check inside Doctor (CLI & Studio modal)**: `rebound-mcp doctor` (both `--json` and text output) and the Studio Health Check modal now show your resolved public Funnel IP, `/.well-known/*` discovery health, any blocking root `/` route with a 1-click cleanup button right inside Doctor, and per-project reachability (without ever logging or exposing tokens).
- **Automated web-client discovery & zero-warning CI hardening**: both Node and Rust test suites now assert RFC 9728 `/.well-known/*` `404` + CORS headers, `401` on `/oauth/register`, `HEAD /mcp/<token>`, and `tools/list`, and CI enforces `RUSTFLAGS="-D warnings"`.

**Technical** :
- `rust/src/tunnel.rs`, `rust/src/config.rs`, `rust/src/ui.rs`: added `is_local_target_in_ports()` (with unit test), moved `effective_tunnel_mode_for_folder()` into `config.rs`, and upgraded `verify_and_heal_public_funnel_gateway()` with parallel `probe_routes_partition()` and per-slug partial-outage cycling.
- `rust/src/sandbox.rs`, `rust/src/main.rs`, `interface/{app.js,textes.json}`: added `publicFunnelCheck` to `build_doctor_report()` (gated under `EASY_MCP_SKIP_ENV_PROBES=1` / `EASY_MCP_NO_TS_BOUNCE`), CLI summary line in `Commands::Doctor`, Doctor modal card (`ui.doctor.card_public_funnel`) + 1-click root cleanup button (`ui.doctor.fix_root_btn`).
- `test-durci.js`, `test-rust.js`, `rust/src/aistudio.rs`, `.github/workflows/ci.yml`: added RFC 9728 / CORS / `tools/list` / `publicFunnelCheck` assertions, gated test-only `AiStudioManager::start_with_endpoint` under `#[cfg(test)]`, and set `RUSTFLAGS: "-D warnings"`.

## [3.33.1] - 2026-12-10 — Real Public Funnel IP Probe, Stale Root Route Detection & OAuth Well-Known 404

### Added & Fixed

**Plain** :
- **Real public internet Funnel probes (no longer fooled by local MagicDNS)**: `rebound-mcp` now resolves your Tailscale Funnel hostname via public DNS-over-HTTPS (`dns.google` / `cloudflare-dns.com`, skipping `100.64.0.0/10` MagicDNS loopback) and pins its gateway probes to the real public ingress IP.
- **Detection and 1-click removal of dead root `/` Funnel routes**: when an unrelated root `/` Funnel handler (such as a proxy pointing to a dead LAN IP from a previous home network) times out on `/.well-known/oauth-protected-resource` and blocks Gemini Web / Claude before they can reach any `/<slug>/mcp/...` endpoint, `rebound-mcp` detects it automatically and surfaces a 1-click **Remove dead root route /** banner without touching any of your project routes.
- **Clean RFC 9728 `404` on `/.well-known/*`**: when OAuth is off, both the Rust and Node MCP servers now return `404 Not Found` (with CORS headers) on `/.well-known/*` discovery probes instead of `401 Unauthorized` or stale OAuth metadata, while keeping `/oauth/register` locked at `401`.

**Technical** :
- `rust/src/tunnel.rs`: added `is_cgnat_tailscale_ip()`, `probe_http_client_for_host()`, `resolve_public_funnel_ip()`, `parse_root_funnel_proxy_json()`, `query_root_funnel_proxy()`, `probe_root_well_known()`, `remove_funnel_root_route()`, and unit tests `parse_root_funnel_proxy_json_extracts_root_proxy_only` & `is_cgnat_tailscale_ip_distinguishes_magicdns_from_public_funnel`.
- `rust/src/server.rs`, `server.js`: returned `404 Not Found` with CORS on `/.well-known/*` when OAuth is disabled (preserving `401` on `/oauth/register`).
- `rust/src/ui.rs`, `interface/{index.html,app.js,textes.json}`, `test-rust.js`, `regressions.json`: added `root_route_blocked_target` in `UiState`, `check_root_funnel_conflict()`, `nettoyer-route-racine` action, `reseau.rootRouteBlocked`/`rootRouteTarget` in `/api/etat`, `#bandeau-root-funnel` banner, and integration assertions.

## [3.33.0] - 2026-12-10 — Network Switch & Tailscale Wake-Up Resilience + Project Removal Config Choice

### Added & Fixed

**Plain** :
- **Automatic recovery on network switches (e.g. Wi-Fi to mobile hotspot) & offline/online transitions**: `rebound-mcp` now monitors active host network interfaces without spawning subprocesses, detects IP/gateway changes and browser `online`/`offline` events, debounces route stabilization, clears stale retry backoffs, refreshes Cloudflare & Tailscale Funnel tunnels automatically, and shows `Offline` / `Reconnecting...` status in the top bar pill (now clickable for both Tailscale Funnel and Cloudflare).
- **Silent Tailscale wake-up when closed or stopped**: when Tailscale is closed or `Stopped`, `rebound-mcp` now silently starts `tailscale-ipn` in the background (without stealing window focus) and runs `tailscale up` instead of failing on `tailscale down`, and probes the public Funnel gateway with fresh non-pooled HTTP sockets so network changes never pass or fail on stale connections.
- **Browser extension network resilience**: the AI Studio / Gemini Web bridge extension now reconnects enabled MCP projects automatically on `online` events and waits 1.5 s before retrying transient `502`/`503`/`504`/network errors.
- **Project removal choice (keep settings vs wipe config)**: removing a permanent project now opens a clear dialog letting you choose between **Remove (keep settings)** or **Remove + wipe config** (clearing per-project overrides, recent entry, favorites pin, and undo history without ever touching files in your project folder on disk).

**Technical** :
- `rust/src/platform.rs`: added `network_fingerprint()` (UDP route probe + Win32 `GetIpAddrTable`), `is_process_named_running()`, and `launch_tailscale_background()` (`CREATE_NO_WINDOW` on Windows, `open -g -a Tailscale` on macOS, guarded by `EASY_MCP_NO_TS_BOUNCE`).
- `rust/src/tunnel.rs`: added `TailscaleSnapshot` + `parse_tailscale_status_json()`, `tailscale_snapshot()`, `probe_http_client()` (`pool_max_idle_per_host(0)`), `ensure_tailscale_running()`, upgraded `bounce_tailscale_connection()` to wake stopped/closed daemons, and wired `ensure_tailscale_running()` into `start_tunnel()`.
- `rust/src/server.rs`: cleared `tun.error` in `/api/set-public-url`, added `/api/refresh-tunnel`, and added network-change / exited-`cloudflared` auto-heal to the `serve` heartbeat loop.
- `rust/src/config.rs`: added `remove_recent_project_in_home()`, `remove_recent_project()`, `purge_project_config_in_home()`, and `purge_project_config()`.
- `rust/src/ui.rs`: added `UiState` network state (`network_online`, `tailscale_recovering`, `network_status_note`, `force_network_check`), 5 s `tokio::select!` network/wake-up watchdog, `sync_served_public_url()`, `refresh_cloudflare_instances()`, `verifier-reseau` action, `reseau` payload in `/api/etat`, `supprimerConfig` support in `supprimer-permanente`, and Tailscale host drift reconstruction in `handle_ui_mcp()` / `resolve_verified_mcp_link()`.
- `interface/{index.html,app.js,app.css,textes.json}`, `extensions/aistudio-bridge/background.js`, `test-rust.js`, `regressions.json`: added `#modal-supprimer-projet`, `majPiluleTunnel()`, `online`/`offline`/`visibilitychange` handlers, 10 balanced FR/EN i18n keys, extension reconnect/retry, and end-to-end tests.

## [3.32.2] - 2026-12-10 — Automatic Chrome/Brave Extension Self-Update & Hot Tab Re-Injection

### Added & Fixed

**Plain** :
- **Automatic browser extension sync on disk**: `rebound-mcp` now embeds all 11 files of `extensions/aistudio-bridge/` and automatically synchronizes its managed extension directory (`<config-dir>/extension/aistudio-bridge`, plus any existing non-git `<exe-dir>/extensions/aistudio-bridge`) whenever `rebound-mcp` starts or auto-updates.
- **Hands-free extension auto-reload**: the Chrome/Brave extension checks for newer versions on disk (`manifest.json`) and on connected `rebound-mcp` servers every 2 minutes and on connect, then reloads itself automatically (`chrome.runtime.reload()`) with a loop-protection guard (max 2 attempts per version in 10 minutes + fallback banner in the popup if loaded from an unsynced copy).
- **Zero-refresh hot tab re-injection**: upon updating or restarting, the extension automatically re-injects updated scripts into already-open `aistudio.google.com` and `gemini.google.com` tabs and cleanly takes over from the previous instance without requiring a manual page refresh.

**Technical** :
- `rust/src/aistudio.rs`, `rust/src/ui.rs`: added `EMBED_EXTENSION_FILES`, `managed_extension_dir()`, `sync_unpacked_extension_to()`, and `sync_unpacked_extension_dir()` invoked on UI startup and wired into `/api/snippets` (`aiStudioExtDir`), plus unit test `sync_unpacked_extension_writes_all_files_and_is_idempotent`.
- `rust/src/server.rs`, `server.js`: exposed live `version` in `GET /mcp` (and read `package.json` version in `server.js` `serverInfo`).
- `extensions/aistudio-bridge/{manifest.json,protocol.js,background.js,content.js,autocontinue.js,popup.html,popup.js}`: added `alarms` and `scripting` permissions, `compareSemver()`, `planExtensionAutoReload()`, periodic `checkForExtensionUpdate()`, `reinjectSupportedTabs()` on `onInstalled`/`onStartup`, graceful `Extension context invalidated` shutdown in `content.js`, and popup version badge/reload fallback; covered in `test-aistudio-bridge.js`.

## [3.32.1] - 2026-12-10 — Tailscale Launch & Wake-Up Resilience, Public Gateway Probe & 1-Click Reconnect

### Added & Fixed

**Plain** :
- **Automatic Tailscale refresh on launch & wake-up (ON by default, toggleable in *Settings -> Connection & Tunnel*)**: when `rebound-mcp` starts (or when the PC wakes from sleep/hibernation), it cleanly cycles Tailscale (`down` -> `up`, with safe fallback to route re-binding if operator permissions are restricted) and re-registers active Rebound Funnel routes (`off` -> `--bg`) without ever touching non-Rebound Funnel routes — fixing the "Tailscale gateway unreachable" error on Gemini Web / Claude when relaunching `rebound-mcp`.
- **End-to-end public Funnel gateway health probe**: every 60 s, if a local project server is healthy on `127.0.0.1`, `rebound-mcp` sends a token-free `HEAD` check to its public Funnel route (`/<slug>/favicon.ico`) and automatically self-heals stale gateways (route cycle -> Tailscale reconnect, bounded by exponential backoff).
- **1-click `↻ Tailscale` reconnect button & clickable topbar Tunnel pill**: force a full Tailscale + Funnel route refresh in one click without restarting your projects.
- **Startup hardening & restart race fix**:
  - Awaited `remove_funnel_path()` inside `stop_permanent_by_port()` so rapid project restarts can no longer delete the freshly created Funnel route.
  - Added automatic stale `funnel.lock` cleanup at startup (by age or dead PID) and up to 15 s wait for the Tailscale daemon during OS boot.

**Technical** :
- `rust/src/tunnel.rs`: added `cleanup_stale_funnel_lock()`, `tailscale_installed()`, `wait_for_tailscale_ready()`, `bounce_tailscale_connection()`, `cycle_funnel_path()`, and `probe_public_funnel_route()` + unit test `cleanup_stale_funnel_lock_removes_dead_pid_lock`.
- `rust/src/ui.rs`, `reglages/donnees.ps1`: added global setting `easy:tailscaleRefreshOnLaunch` (default `True`), wall-clock wake-up detection (`> 45 s` jump), 60 s public gateway probe (`verify_and_heal_public_funnel_gateway()`), `reparer-tailscale` action, switched `reparer-tunnel` to `cycle_funnel_path()`, and awaited `remove_funnel_path()` in `stop_permanent_by_port()`.
- `interface/index.html`, `interface/app.js`, `interface/app.css`, `interface/textes.json`: added `#btn-reconnect-tailscale`, made `#barre-tunnel-pill` clickable in Funnel mode, and added balanced FR/EN keys (`cfg.ts_refresh_launch.*`, `ui.proj.reconnect_ts*`, `srv.act.ts_reconnected`).

## [3.32.0] - 2026-12-09 — Studio IDE Mode (Solo), Claude-Native Harness Hierarchy, Session Deduplication & Windows PE Hardening

### Added & Fixed

**Plain** :
- **Studio IDE Mode (Solo view only, OFF by default in Display menu)**: toggle **IDE mode (Solo)** inside **Display** to edit files directly in Studio (`Ctrl+S`, `Tab`/`Shift+Tab`, syntax highlighting, line numbers, live status bar, create/rename/delete files from the tree) and run shell commands interactively from the Studio Terminal bar (`Enter`, `Up/Down` history, `Stop`/`Ctrl+C`, live `stdin>` input for running processes). Auto-pauses *Follow live* while editing, protects against agent/disk overwrites with a non-destructive conflict bar (*Reload from disk* / *Overwrite anyway*), records every human edit in unified Undo history, and stays strictly disabled in Multi view and read-only tokens.
- **No more duplicate agent cards per request in Studio**: sequential stateless requests from the same client/discussion (such as Gemini Web re-initializing per tool call) now collapse into a single agent card with aggregated call counts and preserved conversation title, while genuinely concurrent live sessions and differently titled chats stay distinct.
- **Claude-native conversation startup hierarchy & `/rebound-harness`**: `rebound-mcp` now mirrors Claude Code's real startup chain — discovering and running `SessionStart` hooks, traversing ancestor workspace `CLAUDE.md` / `.claude/settings.json`, loading `.claude/rules/*.md` and `CLAUDE.local.md` (honoring `claudeMdExcludes`), and reading per-project Claude Auto-Memory (`~/.claude/projects/<encoded>/memory/MEMORY.md`). `/rebound-harness` and the `Setup Harness` button now audit this full hierarchy without duplicating inherited layers.
- **Relative `instructionsFile` support (no forced absolute path)**: saving a relative path like `AGENTS.md` in *Settings -> AI, MCP & Tools* now succeeds cleanly in both global and per-project settings, resolves against each opened project folder at runtime (Rust & Node), and deduplicates against already-injected project docs.
- **Windows Defender false-positive hardening**: embedded complete PE `VS_VERSION_INFO` metadata and a standard Windows `RT_MANIFEST` (`asInvoker`, Win10/11 compatibility, `longPathAware`) via `rc.exe`, and switched release builds to `strip = "debuginfo"` (standard unwind tables) so unsigned Windows binaries do not trigger ML stub heuristics.
- **Automatic session wrap-up at >=90% quota (ON by default, anti-model-degradation)**: both the Google AI Studio bridge (`content.js` / `protocol.js` / `background.js`) and the Gemini Web / Claude / ChatGPT Auto-Continue controller (`autocontinue.js`) now automatically inject a clean session wrap-up prompt once context or turn quota reaches 90%+ (asking the agent to checkpoint work, update `NEXT_SESSION.md` / `plan_manage`, and conclude with `[REBOUND_DONE]` before model reasoning degrades). Configurable toggle in settings.

**Technical** :
- `rust/src/tools.rs`, `rust/src/server.rs`, `rust/src/ui.rs`, `rust/src/scene.rs`, `server.js`: added Admin-only `/api/studio-write` (SHA-256 optimistic concurrency guard + unified `with_write_history`), `/api/studio-file-op` (`create`/`mkdir`/`rename`/`delete`), `/api/studio-exec` (decoupled from MCP `disableShell`, respects `readOnly` and active sandbox), `/api/studio-exec-stdin`, and `GET /api/studio-job`; added `hash` to `read_scene_file_window()` and `studioIdeMode` to `ALLOWED_UI_PREFS`.
- `interface/index.html`, `interface/app.js`, `interface/app.css`, `interface/textes.json`: added `#toggle-ide-mode`, zero-dependency overlay code editor (`#ide-editor-wrap`, automatic plain fallback >3000 lines), `#ide-conflict-bar`, tree file actions, interactive `#ide-term-bar`, and 29 FR/EN i18n keys.
- `rust/src/mcp.rs`: updated `SessionHub::visible_sessions_ranked()` to merge idle/stateless repeat sessions per client/title and updated unit test `stateless_sequential_requests_collapse_into_one_agent_while_concurrent_stay_distinct`.
- `rust/src/hooks.rs`, `rust/src/skills.rs`, `server.js`, `extensions/aistudio-bridge/{autocontinue,content}.js`: added `HookEvent::SessionStart`, ancestor workspace traversal, `.claude/rules/*.md`, `CLAUDE.local.md`, `claudeMdExcludes`, `encode_claude_project_key()` + `MEMORY.md` auto-memory, and unit test `claude_native_hierarchy_discovers_session_start_rules_ancestors_and_memory`.
- `rust/src/ui.rs`, `reglages/donnees.ps1`, `server.js`: allowed relative `rules.instructionsFile` without requiring an absolute path on save and resolved it per project root.
- `rust/build.rs`, `rust/Cargo.toml`: generated `VS_VERSION_INFO` + `RT_MANIFEST` resources and set `strip = "debuginfo"` with standard unwind.

## [3.31.3] - 2026-12-09 — Native Claude Plugin Cache & MSIX Auto-Discovery + Full Rebound Config Audit in `/rebound-harness`

### Added

**Plain** :
- **Zero-config Claude plugin & Claude Desktop MSIX auto-discovery**: `rebound-mcp` now automatically discovers skills and MCP servers from `~/.claude/plugins/cache/<marketplace>/<plugin>/<version>/` (picking the latest version per plugin), `~/.claude/.claude.json`, and Windows Store / MSIX Claude Desktop packages (`%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude\...`) — eliminating manual path entry in *Settings -> AI, MCP & Tools*.
- **Full Rebound config alignment in `/rebound-harness`**: the built-in `/rebound-harness` skill now audits both the project harness (`AGENTS.md`, `CLAUDE.md`, `NEXT_SESSION.md`, skills, hooks) and your *Settings -> AI, MCP & Tools* rules (`blockedPaths`, `readOnlyFiles`, `warnOnRead`, `instructionsFile`, `extraInstructions`, `passExternalImages`) against what `rebound-mcp` already auto-discovers natively.
- **Flatter, 1-click Integrate UI (no nested sub-menus)**: removed nested tab bars inside *Integrate*; **MCP Clients** now shows all client snippets (`MCP URL`, `Claude Desktop`, `Gemini CLI`, `VS Code`, `SSE`) simultaneously in a 2-column card grid with 1-click Copy, **Google AI Studio** is promoted to a direct top-level tab, and **Servers & API** displays all templates directly as cards.

**Technical** :
- `interface/app.js`, `interface/app.css`: flattened `rendrePanneauIntegrer()` to 4 direct top-level views (`MCP Clients`, `Google AI Studio`, `Widgets`, `Servers & API`) and replaced nested `integrer-tabs` inside MCP Clients & Servers with responsive 2-column `.integrer-cards-grid` cards.
- `rust/src/skills.rs`, `server.js`: added `collect_claude_plugin_cache_skill_dirs()` (latest version per plugin in `~/.claude/plugins/cache`) and `collect_claude_desktop_msix_skill_dirs()` (Windows MSIX `Packages/Claude_*/LocalCache/Roaming/Claude/{skills,local-agent-mode-sessions/skills-plugin}`), updated `BUILTIN_REBOUND_HARNESS_MD`, and added unit test `claude_plugin_cache_picks_latest_version_skills_dir`.
- `rust/src/mcp_hub.rs`: added `~/.claude/.claude.json`, `collect_claude_plugin_cache_mcp_files()` (latest `.mcp.json` per plugin), and `collect_claude_desktop_msix_mcp_files()` to `discover_machine_mcp_servers()`, plus unit test `claude_plugin_cache_mcp_discovery_picks_latest_version`.

## [3.31.2] - 2026-12-09 — Built-In `/rebound-harness` Skill, 1-Click Integration Button & First-Run Fixes

### Added & Fixed

**Plain** :
- **Built-in `/rebound-harness` skill**: every `rebound-mcp` project now ships with an integrated `/rebound-harness` skill (aliases: `rebound-setup`, `harness-setup`, `harness`) that audits the workspace read-only and initializes or synchronizes `AGENTS.md`, `CLAUDE.md`, `NEXT_SESSION.md`, project skills, and `.claude/settings.json` hooks without overwriting existing user rules.
- **1-click `Setup Harness` button with confirmation in browser integrations**: added a **Setup Harness** button in both the Gemini Web / Claude / ChatGPT Auto-Continue drawer and the Google AI Studio cockpit. Clicking it opens an inline confirmation card with an editable prompt preview before automatically injecting and submitting `/rebound-harness` into the chat composer.
- **First-run onboarding & spawn resilience fixes**:
  - Choosing a custom config/data folder during the Setup Guide now applies automatically when picked via **Browse...**, when advancing to the next step, and before saving — preventing `Config directory is not writable` errors on restricted user profiles.
  - Fixed a `normPath is not defined` UI error in Settings project scope selection.
  - Fixed `spawn failed (...): os error 2` when launching a project if the executable was moved or renamed while `rebound-mcp` was running, with automatic fallback resolution and a clear relaunch message if still missing.

**Technical** :
- `rust/src/skills.rs`, `server.js`: added embedded `BUILTIN_REBOUND_HARNESS_MD` (`source = "builtin"`), preserved built-in skills even when `autoDiscoverSkills = false`, and added unit & E2E coverage in `rust/src/skills.rs`, `test-rust.js`, and `test-durci.js`.
- `extensions/aistudio-bridge/autocontinue.js`, `extensions/aistudio-bridge/content.js`: added `HARNESS_COMMAND`, `buildHarnessCommandPrompt()`, inline `.confirm-box` confirmation state (`harnessConfirmOpen` / `harnessDraft`), and auto-submit via `adapter.submitPrompt` / `submitPromptToAiStudio`, verified in `test-aistudio-bridge.js`.
- `interface/app.js`: hoisted `normPath` to module scope, added `syncGuideDataDirIfPending()` triggered on `#guide-datadir-browse`, `#guide-next` (step 0), and `appliquerChoixGuide()`.
- `rust/src/ui.rs`: added `resolve_rebound_exe()` / `resolve_rebound_exe_from()` (with unit test `resolve_rebound_exe_recovers_renamed_or_moved_binary`) used by both `spawn_permanent_child` and simple start.

## [3.31.1] - 2026-12-09 — Single-Row Adaptive Top Bar Compaction & Non-Blocking Releases

### Changed

**Plain** :
- **Strict single-row top bar with priority compaction**: all controls now stay on a single row instead of wrapping tabs onto a second row. When horizontal space runs tight, items compact in strict priority order: **Title (logo + version only)** → **Ctrl+K (icon only)** → **Funnel (centered status dot only)** → **Tab labels (icons only)**.
- **Centered Tunnel / Funnel pill**: vertically and horizontally centered the Funnel label and status dot inside the top-bar pill.
- **Instant public Windows releases, non-blocking Linux & macOS CI**: `scripts/publier-release.ps1` now publishes the release immediately as `Latest` with `rebound-mcp-windows-x64.exe` and `SHA256SUMS.txt`, while GitHub Actions attaches Linux and macOS binaries independently so macOS runner capacity outages never leave a release hidden in Draft.

**Technical** :
- `interface/app.css`, `interface/app.js`: removed the `<= 1180px` 2-row top-bar grid wrap, added overflow-driven `.compact-titre`, `.compact-palette`, `.compact-funnel`, `.compact-tabs` classes applied in order by `ajusterModeInstancesBarre()`, and centered `.barre-statut-pill` / `#barre-tunnel-txt` / `.btn-palette-top`.
- `scripts/publier-release.ps1`, `.github/workflows/release.yml`: published `Latest` with Windows x64 + initial `SHA256SUMS.txt` immediately, split CI into independent `build-linux`/`publish-linux` and `build-macos`/`publish-macos` jobs refreshing `SHA256SUMS.txt` over all attached assets.

## [3.31.0] - 2026-12-09 — AI Studio Power Suite Overhaul: Zero Hardcoded Limits, Human-Like Virtual Cursor Control & Persistent Presets

### Added

**Plain** :
- **Configurable presets with zero hardcoded limits**: replaced the hardcoded 25-turn cap with persistent presets (**10**, **25**, **50**, **100**, **Unlimited**, or custom `0..5000`) plus presets for reply delay (`0..1000 ms`), result budget (`120k..650k`), context-alert thresholds (`50/70%`, `60/80%`, `75/90%`), and user-saved custom Run Settings profiles (`+ Save preset`), all synced between the AI Studio cockpit and *Integrate -> Google AI Studio*.
- **Human-like AI Studio operation with independent virtual cursor**: AI agents can now list real available models (`aistudio_list_models`), configure **Top-P**, **Media Resolution**, **Structured Output**, **Stop Sequences**, and auto-expand the *Tools* section, inspect and click any visible AI Studio UI control via background CDP input + the click-through virtual cursor overlay (`aistudio_ui_action`, never moving your physical mouse or stealing focus), attach local project files/media directly (`aistudio_attach_files`), sync Native Function Calling (`aistudio_sync_native_fc`), and adjust bridge presets (`aistudio_set_settings`).
- **Auto-starting Handoff & Swarm tabs + Dedicated Window button**: newly opened Handoff and Swarm tabs can automatically inject instructions, apply a preset profile, and submit their seed prompt; added the 1-click **Launch dedicated window** button directly in *Integrate -> Google AI Studio*, Monaco editor extraction for Build/Apps sync, and `Rebound:` voice-trigger detection on `/live`.
- **Gemini Web Auto-Continue prefers Always allow**: automatic tool-permission approval now prioritizes **Always allow / Toujours autoriser** ahead of chat-scoped or single-use buttons so long autonomous runs do not stall on repetitive prompts.

**Technical** :
- `rust/src/virtual_mouse.rs`, `rust/src/aistudio.rs`, `rust/src/ui.rs`: added `animate_overlay_at()` / `hide_overlay()`, persisted `AiStudioPrefs` / `BridgeSettings` (`mode`, `autoInject`, `maxConsecutiveTurns` with `0` = unlimited, `turnDelayMs`, `resultBudgetChars`, `contextWarnPct`/`contextCriticalPct`, `virtualCursor`, `autoSubmitSeed`, `autoPilot`, `dynamicThinking`, `defaultProfile`, `customProfiles`) in `config.json`, added background CDP primitives (`CDP_CLICK_POINT`, `CDP_MOVE_POINT`, `CDP_SCROLL_POINT`, `CDP_PRESS_KEY`), `READ_PROJECT_FILES_FOR_ATTACH` (with project boundary & secret guards), `SeedTabPayload`, and `format_tool_results_xml_with_budget`.
- `extensions/aistudio-bridge/protocol.js`, `power.js`, `content.js`, `background.js`, `autocontinue.js`: fixed `readToggleState()` (`found.checked` instead of calling DOM methods on the wrapper object), fixed `selectModelDom()` exact-hint matching, added `humanClick`/`humanPressKey`/`humanScroll`, `ensureToolsSectionOpen`, `listAvailableModelsDom`, `setTopPDom`, `setMediaResolutionDom`, `addStopSequencesDom`, `inspectUiControlsDom`, `performUiActionDom`, `extractBuildDomFiles`, `getTurnCap()` supporting `0` = unlimited, 5 new self-control meta-tools, and Priority 5 for `Always allow` / `Toujours autoriser` in `isAllowButtonLabel()`.
- `interface/app.js`, `interface/textes.json`, `extensions/aistudio-bridge/README.md`: added the persistent Power Suite presets panel and `aistudio-launch` button in *Integrate -> Google AI Studio* (FR/EN parity).
- Covered by expanded tests in `test-aistudio-bridge.js` and `rust/src/aistudio.rs` (`bridge_settings_unlimited_turns_presets_and_safe_attachments_work`).

## [3.30.2] - 2026-12-09 — Split Project Selector with 1-Click Link Copy & Local Windows Release Upload

### Changed

**Plain** :
- **Smart split project selector in the top bar**: even when active projects collapse into the compact dropdown selector, a 1-click **Copy MCP link (`🔗`)** button stays integrated right inside the selector capsule (and remains on every inline project pill when space allows).
- **Faster Windows releases without duplicate CI builds**: `scripts/publier-release.ps1` now uploads the locally compiled and verified Windows binary directly to the draft GitHub Release, while GitHub Actions builds Linux & macOS and still generates a complete 5-platform `SHA256SUMS.txt`.

**Technical** :
- `interface/index.html`, `interface/app.css`, `interface/app.js`: wrapped `#btn-instances-menu` and a dedicated `#btn-inst-active-copy` (`data-action="lien"`) inside `.inst-split` so 1-click MCP link copy is always accessible directly from the main top-bar selector in collapsed mode as well as on every `.inst-pill` in inline mode.
- `scripts/publier-release.ps1` & `.github/workflows/release.yml`: uploaded `rebound-mcp-windows-x64.exe` from the local release build to the draft release prior to tag creation, removed the redundant `windows-latest` CI matrix job, and downloaded the pre-built `.exe` in the `publish` job to include it in `SHA256SUMS.txt`.

## [3.30.1] - 2026-12-09 — Cleaner Top Bar, Inline Project Pills & Accurate Blocked-Agent Alerts

### Changed

**Plain** :
- **Streamlined top bar**: **Integrate** is now a first-class main tab (`Alt+3`, Settings is `Alt+4`), the **Guide** button moved out of the top bar into the Settings sidebar, and the redundant top-bar **Copy MCP link** button was removed.
- **Inline project pills when space allows**: active projects now display directly in the top bar with their quick link-copy (`🔗`) button whenever they fit, falling back to the compact dropdown selector automatically only when the bar runs out of horizontal room.
- **No more false "Agent blocked" alerts**: removed the 45-second mid-burst silence heuristic that triggered after normal turns, raised active-call stuck thresholds (90 s standard, 180 s for long-running commands/jobs/pushes/external MCP calls), and required 4 consecutive recent errors (within 2 minutes) before flagging an error streak.

**Technical** :
- `interface/index.html`, `interface/app.js`, `interface/app.css`: converted `#modal-integrer` into `<section data-panneau="integrer">`, updated `ORDRE_ONGLETS` to `['lancer', 'studio', 'integrer', 'reglages']`, added `#btn-nav-guide` in `#reglages-nav`, removed `.boutons-barre` and `#btn-guide` from `.barre-droite`, and added `#instances-inline` + `ajusterModeInstancesBarre()` (with `ResizeObserver` on `.barre`).
- `interface/app.js` (`evaluerAlertesBlocage`) & `rust/src/ui.rs` (`collect_background_alerts`, `/api/mcp` `derniers`): removed `sitewait` false-positive heuristic, added tool-aware stuck-call thresholds (`180_000` ms for `execute_command`/`interact_job`/`run_task`/`git_push`/`batch`/`ext_call`/`start_job`, `90_000` ms otherwise), exposed `ts` on recent calls, and required `streak >= 4` with latest error within `120 s`.

## [3.30.0] - 2026-12-09 — Independent Virtual Mouse & Physical Mouse Protection

### Added

**Plain** :
- **Built-in independent virtual mouse (`virtual_mouse`)**: AI agents can now inspect windows, capture off-screen screenshots, click, scroll, type, and press keys in the background using their own colored click-through overlay cursor — without ever moving your physical mouse or stealing window focus.
- **User physical mouse protection (`rules.protectUserMouse`, ON by default)**: prevents AIs from hijacking your real mouse cursor or focus across external MCP servers and shell commands — enforces background mode and a per-session overlay cursor on `cua-driver`, blocks `foreground`/`desktop`/`bring_to_front` escalations, blocks physical-mouse MCP tools (`windows-mcp`), and blocks shell mouse-hijack scripts (`SetCursorPos`, `SendInput`, `pyautogui`, `xdotool`, `cliclick`, `nircmd`).
- **Isolated Windows session preset (`anode`) & mouse-mode badges**: added the 1-click `anode` preset (Windows 10/11 Pro isolated child session with its own dedicated mouse/keyboard) and clear badges (*Virtual mouse*, *Isolated session*, *Browser CDP*, *Physical mouse*) on every Computer Use preset in Settings.

**Technical** :
- `rust/src/virtual_mouse.rs` (new server module, added to `rust/src/main.rs` & `publish.json`) + `rust/Cargo.toml`: implemented native Win32 click-through layered overlay cursor (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST` with smooth glide, session-colored pointer, AI badge, and click ripples), `EnumWindows`, `PrintWindow(PW_RENDERFULLCONTENT)` background capture + local OCR, Windows UI Automation (`Invoke`/`Toggle`/`Select`/`Expand`/`Value`), and `PostMessageW` mouse/wheel/char/key dispatch, plus clean cross-platform compilation stubs on Linux/macOS.
- `rust/src/config.rs`, `rust/src/security.rs`, `rust/src/mcp_hub.rs`, `rust/src/tools.rs`, `rust/src/mcp.rs`, `rust/src/ui.rs`, `reglages/donnees.ps1`, `server.js`, `interface/app.js`, `interface/textes.json`: added `rules.protectUserMouse` (default `true`), `guard_virtual_mouse_ext_call`, `assert_command_respects_user_mouse`, consolidated `virtual_mouse` MCP tool with live Studio scene events, `anode` preset + `mouseMode` UI metadata, and updated `server_instructions`.
- Covered by new Rust unit tests (`virtual_mouse::tests`, `mcp_hub::tests::protect_user_mouse_guards_cua_driver_and_physical_mouse_mcps`, `security::tests`) and E2E checks in `test-rust.js`.

## [3.29.3] - 2026-12-09 — Multi-Studio Layout, No-Spoiler Studio Animations & Skill Carryover

### Changed

**Plain** :
- **Better 2-project Multi-Studio layout & Session Controls**: two projects sit side by side from ~740 px width, tile panes auto-open only when space allows, the inspector is wider, and the Session Controls drawer scrolls cleanly.

**Technical** :
- `interface/app.css`, `interface/app.js`: added 2-column layout rule (`W >= 740 && W >= H * 0.82`) in `appliquerGeometrieMulti`, raised `@container tile` auto-open thresholds (`660px`/`960px`/`460px`), widened `.multi-tile-side` (`clamp(215px, 28%, 280px)`), and fixed vertical scrolling and `#ligne-auto-approve select.input-compact` sizing inside `.studio-seance-body`.

### Fixed

**Plain** :
- **No-spoiler Studio & Multi-Studio animations**: added lines stay hidden until typed, read scans load their target window before animating without pre-highlighting or clobbering, and the scan beam tracks real line positions.
- **Persistent `use_skill` across rotating MCP sessions**: when an AI client rotates its MCP session ID mid-chat, recent `Skill` calls (client-scoped, 2 h TTL) carry over into fresh session transcripts for skill guards.

**Technical** :
- `interface/app.js`, `interface/app.css`: added `.l.a-ecrire` deferral during diff typing, line-coordinate interpolation in `animerDefilementLecture`, `pourLecture` / `marquerToutLu` handling in `afficherFichierEditeur` and `rendreCodeTuileMulti`, pre-scan window fetch in `jouerSceneTuileMulti`, and `st.animQueue.length === 0` guard in `majTuileMulti`.
- `rust/src/hooks.rs`, `rust/src/mcp.rs`, `server.js`: added `register_session_client` / `recent_skill_lines` carryover (2 h TTL, client-scoped) when initializing fresh `session-<id>.jsonl` transcripts.

## [3.29.2] - 2026-12-09 — Quota-Free GitHub Update Fallback & Honest Error Badge

### Fixed

**Plain** :
- **Quota-free GitHub update fallback**: when `api.github.com` hits its 60 req/h anonymous limit (HTTP 403/429), rebound-mcp now falls back to `/releases/latest` redirects to detect new versions and build direct download links.
- **Honest update error badge**: when a check fails, the Settings badge now shows `⚠ Check failed` instead of `✓ Up to date`, keeps cached release notes intact, and shows the rate-limit reset countdown when available.

**Technical** :
- `rust/src/updater.rs`: added `check_latest_via_web_redirect`, `extract_tag_from_release_url`, `default_asset_name_for`, `format_rate_limit_error` (`x-ratelimit-reset` parsing), and `merge_cached_on_error` in `check_for_update_with_prefs`, plus unit test `quota_free_redirect_helpers_and_cache_merge_work`.
- `interface/app.js`, `interface/app.css`, `interface/textes.json`: added `ui.upd.badge_err` (FR/EN) and `#upd-summary-badge.err` state so `majAffichageUpdate` never renders `✓ Up to date` when `upd.error` is non-empty.

## [3.29.1] - 2026-12-09 — Per-Tab Auto-Continue Isolation, Smooth Changelog UI & Polished Studio Animations

### Changed

**Plain** :
- **Smoother, livelier Studio animations**: the agent cursor now glides along a 16-step curved path with subtle directional banking, a fading 3-dot motion trail on long jumps, an elastic click press, and animated verdict chips; code reading now leaves a soft trailing cyan glow behind the laser scan beam; file-tree bursts ripple cleanly; and terminal commands show a live typing caret.

**Technical** :
- `interface/app.js`, `interface/app.css`: upgraded `animerTrajectoireCurseur` (16-step Bezier + velocity-proportional banking + GPU `tracerSillageCurseur` dots), added `.ligne-scan-trail` + batched geometry reads in `animerDefilementLecture`, switched `#ed-progress-fill` from layout-thrashing `width` to GPU `transform: scaleX(...)`, replaced `.direct.en-action::before` `background-position` and `.etoile` `drop-shadow` with GPU `transform`/`opacity`, added `.arbre-fan-sweep`, `.curseur-clic-pop`, `.verdict-pop`, `.diff-seg-pop`, and live `.invite.en-saisie::after` terminal caret.

### Fixed

**Plain** :
- **Eliminated UI lag in the expanded/fullscreen Changelog modal**: opening the changelog full-screen and scrolling or searching no longer lags — removed stacked full-screen backdrop blur passes, stopped polling from rebuilding the entire changelog DOM every 4 seconds, paused background animations while the modal is open, and enabled off-screen card virtualization.
- **Zero cross-tab plan leakage in Gemini Web Auto-Continue**: each Gemini Web tab now matches MCP ground truth (`plan_manage`, running jobs, pending approvals) strictly to its own conversation/project (with clickable **Auto**, **DOM only**, and project pin chips in the drawer), so a plan from one project never leaks into an unrelated chat.
- **Deterministic `[REBOUND_ASK]` / `[REBOUND_DONE]` stops & no draft prefix after done**: explicit `[REBOUND_ASK]` and `[REBOUND_DONE]` tags always stop Auto-Continue ahead of heuristic phrases or buttons, and manually typed messages after a completed turn are no longer prefixed with `Continue (relance auto #N)`.

**Technical** :
- `interface/app.js`, `interface/app.css`: added signature memoization (`signatureNotesUpdate`) in `rendreNotesDansConteneur` & `majModalChangelog` pills, 120 ms debounce on `#changelog-search`, `body.modal-changelog-open` animation pause, opaque `#modal-changelog` surface (`backdrop-filter: none`), and `content-visibility: auto` + `contain: layout style paint` on `.cl-release`, `.changelog-body`, `.upd-notes-view`, and `.term-bloc`.
- `rust/src/aistudio.rs`, `extensions/aistudio-bridge/autocontinue.js` (`3.29.1`): added per-server `servers[]` in `fetch_autocontinue_ground_truth` + `enrich_ground_truth_servers`, `resolveScopedGroundTruth` + `sessionStorage` per-tab scope chips, `hasExplicitAskTag`/`hasExplicitDoneTag` precedence, and removed `queued_composer_draft` capture on `decision.state === 'done'`.
- Verified with expanded unit tests in `test-aistudio-bridge.js`, `test-scene.js`, and `rust/src/aistudio.rs`.

## [3.29.0] - 2026-12-09 — Universal Harness Hooks & Project Context Auto-Discovery + AI Studio Bridge Return Reliability

### Added

**Plain** :
- **Automatic harness hooks for every AI client**: rebound-mcp now automatically detects and runs project and machine hooks (`PreToolUse`, `PostToolUse`, `UserPromptSubmit`) declared in `.claude/settings.json`, `~/.claude/settings.json`, `.gemini/settings.json`, Antigravity, Cursor, and `.agents/hooks.json`, with a per-session `transcript_path` so skill guards (like `regles-projet`) work identically on Gemini Web, AI Studio, ChatGPT, and Claude Code.
- **Automatic first-call project rules injection**: on a session's first tool call, rebound-mcp automatically appends the project's rules (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, local `@imports`, project skills, active hooks, and `UserPromptSubmit` notes) once, so web MCP clients that ignore `initialize.instructions` still follow project rules without manual prompting.
- **Auto / Manual toggles in Settings**: added two toggles under *Settings -> AI Rules, Skills & Integrations* (**Auto-discover project and global hooks** and **Auto-inject project rules on first tool call**, both ON by default, configurable globally or per project).
- **Clear session ownership in `get_recent_calls` & `list_changes`**: each call and file change now shows `[this session]` vs `[other: <session>]`, along with a live peer-session header, so agents immediately distinguish their own actions from another concurrent session.

**Technical** :
- `rust/src/hooks.rs` (new module, added to `rust/src/main.rs` & `publish.json`) + `server.js` parity: implemented `discover_hooks_with_home`, regex `matcher_matches_tool`, JSONL per-session transcripts (`<data-dir>/transcripts/session-<id>.jsonl` with `cleanup_session_transcript` on `DELETE /mcp` and direct `SKILL.md` read recognition), `run_pre_tool_hooks`, `run_post_tool_hooks`, `run_user_prompt_submit_hooks_with_home`, and bounded `build_session_context_with_home`.
- `rust/src/config.rs`, `rust/src/tools.rs`, `rust/src/mcp.rs`, `rust/src/server.rs`, `rust/src/ui.rs`, `reglages/donnees.ps1`, `interface/textes.json`: added `rules.autoDiscoverHooks` and `rules.autoInjectProjectContext` (default `true`), wired first-call context injection in `handle_rpc` (`tools/call`) with structured-JSON skip guards, and tagged `get_recent_calls` / `list_changes` rows with session ownership + active peer summary.
- Covered by Rust unit tests (`hooks::tests`) and E2E tests in `test-rust.js` and `test-durci.js`.

### Fixed

**Plain** :
- **AI Studio `<rebound_results>` return reliability**: fixed cases where tool calls executed on the server but results never submitted back into the Google AI Studio composer (especially on Windows CRLF output, large `batch_read` responses, or when Angular ignored synthetic input events).

**Technical** :
- `extensions/aistudio-bridge/content.js` (`BRIDGE_VERSION = '3.29.0'`), `background.js`, `manifest.json`: normalized `\r\n` to `\n` in `submitPromptToAiStudio` with a `hadWrittenText` guard, added `CDP_INSERT_TEXT` Angular wake-up when Run stays disabled, replaced fixed sleeps with verified `waitForCondition(didSubmit, ...)`, returned `didSubmit()` instead of unconditional `true`, passed `compactResults` to avoid double serialization, and wrapped Auto-Pilot / `executeAndReply` in `try/catch` with visible toast/log reporting.
- `rust/src/aistudio.rs`: added `compact_or_cap_results_text`, per-request timeouts + `__reboundCdpFlushPending` in `build_cdp_rpc_shim`, `metaKey` support in `CDP_DISPATCH_ENTER`, and `pending_eval_replies` error/exception logging with compact fallback `__reboundCdpReply`.

## [3.28.0] - 2026-12-09 — Rich Resizable Changelog Viewer & Atomic Multi-OS Releases

### Added

**Plain** :
- **Rich, color-coded Changelog Viewer**: release notes are now rendered with clean typography, color-coded section badges (*Added*, *Changed*, *Fixed*, *Security*), distinct **Plain** vs **Technical** blocks (with a 1-click toggle to hide or show technical details), formatted lists, and highlighted inline code.
- **Resizable & Expandable Changelog Modal**: the Settings changelog panel can now be resized vertically, and clicking **Expand** (or **Release notes** from the top bar, banner, or settings) opens a large, corner-resizable modal with a **Fullscreen** toggle, live search filter, quick version jump pills, and a direct **Install now** button.

**Technical** :
- `interface/index.html`, `interface/app.js`, `interface/app.css`, `interface/themes.css`, `interface/textes.json`: replaced `<pre id="upd-notes-pre">` with `#upd-notes-box` / `#upd-notes-view` (`resize: vertical`) and added `#modal-changelog` (`resize: both` + `.fullscreen`), safe DOM Markdown renderer (`rendreMarkdownChangelog`, `rendreReleaseCarte`, `ouvrirModalChangelog`), search & technical toggle persistence, and FR/EN strings.
- `rust/src/updater.rs`: raised per-release notes truncation from 1,800 to 8,000 chars, combined notes cap from 6,000 to 18,000 chars, and cached release history from 8 to 12 versions.

### Fixed

**Plain** :
- **Never publish a Windows-only release again**: public GitHub Releases are now created as drafts until GitHub Actions finishes building and verifying all 5 platform binaries (**Linux x64**, **Linux arm64**, **macOS arm64**, **macOS x64**, **Windows x64**), then promoted to **Latest** atomically.
- **More reliable macOS CI builds**: both macOS architectures (`arm64` and `x64`) now build on a single `macos-15` runner to avoid GitHub runner acquisition timeouts that previously skipped Linux and macOS uploads.

**Technical** :
- `.github/workflows/release.yml`: merged `macos-arm64` and `macos-x64` into one `macos-all` job on `macos-15`, added explicit 5-asset verification before `SHA256SUMS.txt` generation, and promoted draft releases via `gh release edit --draft=false --latest`.
- `scripts/publier-release.ps1`: switched to `--draft` release creation + remote tag push / workflow dispatch (with optional `-Wait` flag) so `Latest` never exposes partial assets.

## [3.27.0] - 2026-12-09 — Clear Multi-Session Identification on the Same Project

### Added

**Plain** :
- **Studio multi-session roster strip**: whenever 2+ AI sessions share a project, a color-coded bar shows each session's name, topic or active focus, last action, 1-click filter, and rename button.
- **Persistent topbar session indicator**: the topbar agent pill now stays visible with colored dots and a 1-click switcher instead of disappearing between tool calls.

**Technical** :
- `interface/index.html`, `interface/app.js`, `interface/app.css`, `interface/textes.json`: added `#studio-sessions-strip`, persistent clickable `#barre-agents-pill`, `majBandeauSessionsStudio`, `ouvrirRenommageSession`, `formaterIdleSession`, and enriched `#sessions-pilules` / `majSessionsSeance`.

### Changed

**Plain** :
- **Readable session names**: numbering stays compact (#1, #2…) instead of drifting to #31 over reconnects, and automatically infers a focus hint from each session's latest work when no title is set.
- **Enriched dropdown & controls drawer**: session rows now display the latest action and a 1-click rename button.

**Technical** :
- `rust/src/mcp.rs`: added `McpSession::recent_targets`, `shorten_session_target`, `infer_session_focus`, `visible_sessions_ranked`, compact numbering in `compute_session_labels`, `autoFocus` fallback in `session_display_info`, and enriched `list_sessions` (`autoFocus`, `recentTargets`, `idleSec`, `activeTool`, `activeTarget`).
- Verified with Rust unit test `session_auto_focus_and_compact_numbering_avoid_agent_31`.

## [3.26.0] - 2026-12-09

### Added & Improved

**Plain words**:
- **Smart Auto-Continue Delay & Async Process Detection (`autocontinue.js`, `mcp.rs`, `server.js`)**:
  - Added protocol tag `[REBOUND_WAIT:Ns]` / `[REBOUND_WAIT:Nm]` and automatic FR/EN detection of in-progress or check-later wording (*"check later"*, *"still running"*, *"en cours"*, explicit wait durations, ETAs) so Auto-Continue waits instead of tight-looping while an external/async process is still running.
  - Added progressive backoff (`1x -> 1.5x -> 2.25x -> 3x -> 4x`, capped at 300 s), a live pill countdown (`Wait 20s`), a 1-click **Continue now** skip button in the drawer, and configurable **Delay before continue (s)**, **Async / check-later wait (s)**, and **Progressive backoff** controls.
  - Hardened Gemini Web Auto-Continue reliability & multi-chat isolation: eliminated `findStopButton` / `isGenerating` false positives (`svg rect` on Send icons and stale `aria-busy`/progress bars in finished or earlier turns), broadened FR/EN cutoff & release phrases, escalated long-running `mcp_busy` states to the smart wait timer, and automatically paused Auto-Continue when switching to a different conversation (while preserving new-chat `/app -> /app/<id>` and `/gem/<g> -> /gem/<g>/<id>` transitions).
- **Simultaneous Multi-Browser CDP Pool (Chrome + Brave + Edge + Vivaldi), Per-Browser Auto-Link & PID Deduplication (`rust/src/aistudio.rs`, `rust/src/ui.rs`, `interface/app.js`, `interface/textes.json`)**:
  - Replaced the single-browser slot in `AiStudioManager` with a concurrent multi-browser pool keyed by process identity (`pid:<pid>` / `port:<port>`) with strict port + PID deduplication and awaited slot teardown before re-attaching, so Chrome and Brave stay linked simultaneously without duplicate process attachments.
  - Added per-browser **Auto-link** checkboxes (`aistudio.autoLinkBrowsers`) with a background auto-link watcher and individual **Link / Unlink** buttons in *Integrate -> Google AI Studio & Gemini Web*.
  - Hardened the Windows remote-debugging auto-approver for Brave (`Brave (AI Studio)` process normalization, broader FR/EN dialog/button patterns, 6-level UIA ancestor walk, keyboard fallback when `InvokePattern` is unavailable, and Debug log traces).
- **Direct Update Actions in the Topbar & Small Square Window Ergonomics (`interface/index.html`, `interface/app.js`, `interface/app.css`, `interface/textes.json`)**:
  - Added an inline **Update** / **Restart & install** action button (with live `%` progress) right next to the topbar version pill, plus a clickable version popover with **Install now**, **Download now**, **Check now**, **Release notes**, **Rollback**, **Update settings**, and an embedded live progress bar — all usable without leaving Studio or Projects.
  - Improved small square window (`400–560 px` / `geo-square`) layout: kept `#brand-version` visible in compact form so the update popover stays reachable, compacted status pills instead of hiding them early, tightened the double topbar spacing, and kept `.studio-topbar` on a single compact row in `geo-square`.
- **AI Studio Agent Auto-Pilot & Self-Configuration Meta-Tools (`extensions/aistudio-bridge/protocol.js`, `power.js`, `content.js`)**:
  - Exposed 5 dynamic AI Studio self-control tools directly to the model (`aistudio_get_state`, `aistudio_configure`, `aistudio_apply_profile`, `aistudio_branch_handoff`, `aistudio_spawn_swarm`) in both `<rebound_call>` System Instructions and Native Function Calling schemas.
  - Injected live `<aistudio_state ... />` runtime telemetry (active model, profile, thinking level, temperature, output length, enabled Google Search / URL Context / Code Execution / Function Calling tools, context usage %) into `<rebound_results>`.
  - Enabled bounded **Agent Auto-Pilot** by default (per-tab toggle, max 3 self-config changes & 1 branch/swarm per turn, anti-oscillation Dynamic Thinking cooldown + automatic `MAX_TOKENS -> Max Output` recovery).

**Technical**:
- Updated `extensions/aistudio-bridge/autocontinue.js` (`AUTOCONTINUE_VERSION` `3.26.0`, `parseWaitDirective`, `detectAsyncProcessWaitCue`, `delaySec`/`isAsyncWait` in `classifyTurnState`, `cooldown` countdown state, drawer delay/async/backoff controls), `rust/src/mcp.rs`, and `server.js`.
- Updated `rust/src/aistudio.rs` (`normalize_browser_family`, `endpoint_identity_key`, `deduplicate_cdp_endpoints`, `ConnectedBrowserInfo`, `BrowserConnSlot`, multi-browser `AiStudioManager`, `auto_link_browsers`, `ensure_auto_link_watcher`, `disconnect_browser`, hardened `build_windows_cdp_approver_script` & `spawn_cdp_prompt_auto_approver`), `rust/src/ui.rs` (`aistudio-prefs` `autoLinkBrowsers`, per-browser `aistudio-disconnect`), `interface/app.js`, and `interface/textes.json`.
- Updated `interface/index.html`, `interface/app.js`, `interface/app.css`, and `interface/textes.json` (`.brand-upd-wrap`, `#btn-topbar-upd-install`, `#topbar-upd-pop`, `stayOnTab` install mode, topbar live progress).
- Updated `extensions/aistudio-bridge/protocol.js` (`AISTUDIO_META_TOOLS`, `isAiStudioMetaTool`, `formatStateMetaTag`), `extensions/aistudio-bridge/power.js` (`readToggleState`, `readRunSettingsStateDom`, `configureAiStudioDom`), `extensions/aistudio-bridge/content.js` (`executeAiStudioMetaTool`, mixed MCP/meta-tool dispatch, `autoPilotEnabled` ON by default with oscillation guard), `extensions/aistudio-bridge/manifest.json`, `test-aistudio-bridge.js`, and Rust unit tests.

## [3.25.0] - 2026-12-09

### Added & Improved

**Plain words**:
- **AI Studio Bridge Reliability & Multi-Tab Concurrency Overhaul (Based on Real Session Audit)**:
  - **Zero Duplicate Execution (Cross-World Lock + In-Flight `batch` Idempotency)**: added a shared DOM takeover lock between the native CDP bridge and the Chrome extension (CDP takes priority and cleanly unmounts the extension on the same tab), plus server-side in-flight deduplication and `idempotency_key` support for `batch` so rapid duplicate submissions wait for and reuse the first execution instead of double-applying edits.
  - **Markdown-Proof JSON Tool Calls**: system instructions now wrap `<rebound_call>` JSON inside a ` ```json ` code fence so AI Studio's Markdown renderer never strips backslashes, escaped quotes, underscores, asterisks, or backticks (with full backward compatibility for raw JSON).
  - **True Multi-Tab Concurrency (AI Studio & Gemini Web)**: `EXECUTE_CALLS` and `GET_AUTOCONTINUE_GROUND_TRUTH` run without holding the shared bridge mutex during HTTP I/O, every AI Studio tab gets its own isolated MCP session and per-tab project preset (`sessionStorage`), and live discovery attaches newly opened AI Studio / Gemini Web tabs automatically.
  - **Cleaner, Larger Tool Results (220k Budget, Line Hints, ANSI Strip & `partial_error`)**: raised the `<rebound_results>` budget from 120k to 220k chars, stripped raw ANSI terminal escape codes, snapped truncations to line boundaries with exact `read_file(offset=..., limit=...)` hints, and surfaced sub-call failures inside `batch` as `status="partial_error" errors="k/n"`.
- **AI Studio Power Suite Profiles & Output Length Control**:
  - **5 Task-Focused Profiles**: replaced the old 4 presets with **Architect**, **Deep Code**, **Fast Exec**, **Debug / Audit** (backward-compatible `analyst` alias), and **Multimodal**.
  - **Real Output Length, Temperature & Model Automation**: profiles now auto-open Run Settings & Advanced Settings when collapsed and configure **Model**, **Thinking**, **Temperature**, **Output length** (clamped to the active model's real DOM maximum, e.g. 65 536 or 8 192), and tool toggles, alongside a 1-click **Max Output** button.
  - **Isolated Dynamic Thinking + `MAX_TOKENS` Recovery**: Dynamic Thinking now adjusts only Thinking level/budget without ever flipping Google Search / URL Context / Code Execution, reacts to `partial_error` batch failures, and automatically boosts Output length to max when `MAX_TOKENS` is hit.

**Technical**:
- Updated `rust/src/harness.rs` (`IdempotencyAcquire`, `IdempotencyStore::begin_or_lookup` / `finish`) and `rust/src/tools.rs` (`batch` added to `IDEMPOTENT_TOOLS` + RAII in-flight deduplication guard in `execute_tool_rich`).
- Updated `rust/src/aistudio.rs` (`TabSessionMode` per-tab MCP sessions + `cleanup_tab`, unlocked `execute_calls_concurrent` & `handle_ground_truth_unlocked`, unconditional `Target.setDiscoverTargets`, `strip_ansi_codes`, `detect_batch_sub_errors`, line-aware `truncate_smart`, 220k `format_tool_results_xml` with `partial_error`, per-tab `UNDO_LAST` project routing, and Rust unit tests).
- Updated `extensions/aistudio-bridge/protocol.js` (fenced ` ```json ` system instructions, `batch` idempotency, `stripAnsiCodes`, `detectBatchSubErrors`, line-aware `truncateSmart`, 220k `formatToolResults`), `power.js` (5 profiles + `PROFILE_ALIASES`, `clampSettingValue`, `ensureRunSettingsPanelOpen`, `ensureAdvancedSettingsOpen`, `setOutputLengthDom`, `setTemperatureDom`, `selectModelDom`, isolated `applyThinkingDom`, `boostMaxOutput` in `suggestThinkingLevel`), `content.js` (cross-world `rebound-aistudio-takeover` lock, per-tab `sessionStorage` preset/profile state, **Max Output** button, isolated Dynamic Thinking, `partial_error` logging), `background.js`, `autocontinue.js`, `manifest.json`, `README.md`, and `test-aistudio-bridge.js`.

## [3.24.0] - 2026-12-09

### Added & Improved

**Plain words**:
- **Major Auto-Updater Overhaul (Streaming Progress, Pre-Staging, Smoke-Test, 1-Click Rollback, Channels & CLI)**:
  - **Smart ETag Polling, Channels & Multi-Version Changelog**: update checks use GitHub `If-None-Match` (`304 Not Modified`) to avoid burning API rate limits, support **Stable** vs **Pre-releases (beta / RC)** channels with full SemVer pre-release ordering, configurable check frequency (**Manual / 1 h / 6 h / Daily**), and aggregate release notes across all skipped versions (`+N releases`).
  - **Real-Time Streaming Progress & Pre-Download Staging**: live download bar with bytes downloaded, total size, percent, and speed (MB/s), plus an optional background **Pre-download & verify** mode (`Download now` / `Restart & install`) so updates install almost instantly.
  - **Strict Safety Checks Before Swap + 1-Click Rollback**: every downloaded binary passes constant-time **SHA-256 verification**, executable magic-header check (PE/ELF/Mach-O), and a **`--version` smoke test** before touching the active binary. The previous executable is automatically snapshotted for **1-click Rollback** (`↩ Roll back to vX.Y.Z`) if needed.
  - **Race-Free Restart & Project Recovery**: the updated binary waits cleanly for the previous PID (`--wait-pid`) before taking the single-instance lock, gracefully restarts active permanent project servers on the new binary, automatically reconnects and reloads the UI, and displays a post-update confirmation banner.
  - **Clickable Version Badge & New CLI Command**: click the top-bar version pill (`v3.24.0 · ⬆ v…`) to jump straight to Updates, or manage updates headless with `rebound-mcp update [--install] [--rollback] [--prerelease] [--json]`.
- **Gemini Web Auto-Continue Polish**: prevented `Check <-> Busy` pill flicker when `mcp_busy` is waiting for a running background MCP job to finish.

**Technical**:
- Rewrote `rust/src/updater.rs` (`UpdatePrefs`, `ReleaseEntry`, `RollbackInfo`, `UpdateProgress`, `UpdateRelaunchState`, `parse_semver_full`, ETag `304` handling, `parse_releases_list`, `build_combined_release_notes`, streaming `stage_update`, `verify_binary_magic`, `smoke_test_binary`, `finalize_swap_and_relaunch`, `verify_rollback_backup`, `apply_rollback_and_relaunch`, `wait_for_pid_exit`, `run_cli_update`, and expanded unit tests).
- Wired `--wait-pid` and `Commands::Update` in `rust/src/main.rs`; added `/api/update/status`, `/api/update/prefs`, `/api/update/stage`, `/api/update/rollback`, async non-blocking `/api/update/install` with active permanent project restart recovery, and periodic background check/pre-staging loop in `rust/src/ui.rs`.
- Upgraded the Updates UI in `interface/index.html`, `interface/app.js`, `interface/app.css`, and `interface/textes.json` (4-step live stepper, real progress bar + throughput, channel/frequency/auto-download controls, rollback button, clickable top-bar version pill, post-update banner, auto-reconnect on restart); added `/api/update/*` E2E checks in `test-rust.js` and smoothed `mcp_busy` state transitions in `extensions/aistudio-bridge/autocontinue.js` (`3.24.0`).

## [3.23.0] - 2026-12-09

### Added & Improved

**Plain words**:
- **Project Folder Icon Everywhere (Dashboard, Embeds, AI Studio, Gemini Web & Web MCP Clients)**: replaced generic folder emojis with each project's real resolved folder icon (`desktop.ini`, `.directory`, project `favicon.*`/`icon.*`/`logo.*`, or HTML `<link rel="icon">`, falling back cleanly to the `rebound-mcp` logo) across every surface:
  - **Local Dashboard & Embeds**: dynamic browser tab favicon, top-bar active project switcher & dropdown menu, Multi-Studio tile headers, Studio minimap `Project` node, Session Controls active-folder KPI, pending access-request banners, Studio empty-state quick-start buttons, Settings scope banner & active-project jump button, `Ctrl+K` Command Palette project actions, pinned folder chips, Integrate & Rename modals, and minimal Embed header bar.
  - **Websites & Browser Overlays**: Google AI Studio floating pill, drawer header, project preset chips, connected list & extension popup now display each folder's icon; Gemini Web Auto-Continue pill and drawer display the icons and chips of active MCP projects; `/api/widgets/summary` exposes per-project `iconUrl` and `/api/project-icon` accepts `?path=`, `?slug=`, or `?port=`.
  - **Website & Windows Icon Resolution**: extended icon discovery to common web project folders (`img`, `media`, `web`, `site`, `client/public`, `frontend/public`, etc.), `.webp` icons, HTML `<link rel="icon">` parsing, Windows-1252 `desktop.ini` decoding, generic `%VAR%` expansion, and inline `data:image/x-icon` fallback for BMP-only `.ico` files.
- **Full UI Ergonomics & Logic Pass**:
  - Preserved open `...` project card menus during periodic refreshes instead of closing them mid-click.
  - Unified Multi-Studio tile MCP link copy (`api('action', { nom: 'lien', port })` + `lienValide` disabled state) with the top bar and project cards.
  - Fixed drag-and-drop folder and missing-folder sandbox launch so the collapsible **+ Add project** drawer opens automatically instead of targeting a hidden input.
  - Added double-click on active project cards to jump straight into Studio, left accent bar on the selected project card, visual divider between permanent and quick-launch actions, 1-click **Settings: `<active project>`** shortcut in Global Settings, contextual hiding of **Expand all / Collapse all** when fewer than 2 collapsible groups are visible, focus management on the Controls drawer, and `Esc` closing for the Factory Reset modal.

**Technical**:
- Updated `rust/src/icon.rs` (`decode_windows_1252`, generic `expand_simple_env`, `extract_smallest_png_from_ico`, `parse_html_link_icon`, `resolved_icon_to_data_url`, `default_icon_data_url`, `project_icon_data_url_or_default`, web subdirs & `.webp` support, unit tests), `server.js` (parity `parseHtmlLinkIcon`, web subdirs, BMP `.ico` fallback), `rust/src/ui.rs` (`resolve_icon_dir_from_query` supporting `path`/`port`/`slug`, `iconUrl` in `build_widgets_summary`), `rust/src/aistudio.rs` (`iconDataUrl` & `defaultIconDataUrl` in `build_state_json` and `GET_AUTOCONTINUE_GROUND_TRUTH`), `extensions/aistudio-bridge/background.js`, `content.js`, `autocontinue.js` (`3.23.0`), `popup.html`, `popup.js`, `manifest.json`, `interface/index.html`, `interface/app.js`, `interface/app.css`, `interface/textes.json`, and `test-rust.js`.

## [3.22.1] - 2026-12-09

### Fixed

**Plain words**:
- **AI Studio & Gemini Web Auto-Continue Now Work Reliably in Background Tabs (No Need to Focus the Tab)**: fixed Chromium background-tab stalls where AI Studio tool execution or Gemini Web Auto-Continue paused until you switched back to the tab.
  - Enabled CDP **Focus Emulation** (`Emulation.setFocusEmulationEnabled`) on every attached AI Studio and Gemini Web tab so Blink keeps focus active for Quill/Angular inputs without stealing your active window or switching tabs.
  - Added an unthrottled host-driven CDP heartbeat (`1.2 s`) + unthrottled `SLEEP_MS` RPC so settle timers, tool scans, state refreshes, and Send/Run polling no longer freeze when Chromium clamps background `setTimeout`/`setInterval` to 60 s.
  - Added trusted background CDP input fallbacks (`Input.insertText` + `Input.dispatchKeyEvent` `Enter` / `Ctrl+Enter`), guarded against minimized-window `0x0` rect false negatives, and attached all already-open AI Studio and Gemini Web tabs immediately even when persistent mode is off.

**Technical**:
- Updated `rust/src/aistudio.rs` (`build_cdp_rpc_shim` `__reboundOnCdpTick`/`__reboundCdpTick`, `Emulation.setFocusEmulationEnabled`, unconditional attachment of all open matching targets, 1.2 s unthrottled `bg_tick` loop, non-blocking `SLEEP_MS`, `CDP_INSERT_TEXT`, and `CDP_DISPATCH_ENTER` CDP handlers, updated Rust unit tests), `extensions/aistudio-bridge/autocontinue.js` (`AUTOCONTINUE_VERSION` `3.22.1`, `bgSleep`, minimized-window `isVisible`, timestamped `pendingSettleDueAt`/`pendingAllowDueAt` driven by `__reboundOnCdpTick`, CDP insert/Enter fallbacks, `state.inFlight` event guards), `extensions/aistudio-bridge/content.js` (`bgSleep`, minimized-window `isVisible`, `__reboundOnCdpTick` background scan + periodic state refresh, CDP `Ctrl+Enter` fallback, `executing` event guards), and `extensions/aistudio-bridge/manifest.json`.

## [3.22.0] - 2026-12-08

### Added & Improved

**Plain words**:
- **Server-Grounded Auto-Continue & Deterministic Protocol Tags (`autocontinue.js`, `aistudio.rs`, `server.rs`)**: replaced fragile text-guessing heuristics with a 3-tier hybrid architecture:
  1. **Live MCP Server Ground Truth**: Gemini Web tabs attached via the direct CDP bridge now receive the `__reboundCdpCall` RPC bridge and query `GET_AUTOCONTINUE_GROUND_TRUTH` across running MCP servers. Auto-Continue automatically waits (`Busy` badge) while background jobs or active tool calls are running, pauses cleanly (`Ask` badge) when an inline `request_access` approval banner awaits the owner, continues automatically with the next step title whenever `plan_manage` has pending/in-progress steps, and stops (`Done` badge) as soon as all plan steps are marked complete.
  2. **Explicit Protocol Tags (`[REBOUND_DONE]` / `[REBOUND_ASK]`)**: MCP `server_instructions` and continuation prompts now instruct the model to end with `[REBOUND_DONE]` when finished or `[REBOUND_ASK]` when waiting for human choice/credentials, with anti-quotation filtering so backticked or fenced examples never trigger false stops.
  3. **Strict Submission Verification & Cockpit Diagnostics**: `submitPrompt` now verifies composer clearing or streaming start after Send click and `Enter` fallback, surfacing explicit diagnostic errors and live MCP ground-truth status (`v3.22.0`) inside the cockpit drawer instead of failing silently on `Idle`.

**Technical**:
- Updated `rust/src/harness.rs` (`PlanStore::summary_json`), `rust/src/server.rs` (`plan` and `pendingAccessRequests` in `/api/dashboard`), `rust/src/mcp.rs` & `server.js` (`[REBOUND_DONE]`/`[REBOUND_ASK]` + `plan_manage` guidance in `server_instructions`), `rust/src/aistudio.rs` (`build_cdp_rpc_shim`, `build_cdp_gemini_script` binding `__reboundCdpCall`, `fetch_autocontinue_ground_truth`, `GET_AUTOCONTINUE_GROUND_TRUTH`, unit tests), `extensions/aistudio-bridge/autocontinue.js` (`AUTOCONTINUE_VERSION` `3.22.0`, `stripQuotedProtocolTags`, `[REBOUND_ASK]` support, ground-truth precedence in `classifyTurnState`, step-aware `buildContinuationPrompt`, verified `submitPrompt`, cockpit version + ground-truth line), `extensions/aistudio-bridge/manifest.json`, `test-aistudio-bridge.js`, and aligned all 7 published docs to `3.22.0`.

## [3.21.1] - 2026-12-08

### Fixed

**Plain words**:
- **Auto-Continue No Longer Gets Stuck on `Idle` (`autocontinue.js`)**: switched the default trigger mode when you turn Auto-Continue **ON** on a tab to **Until "All done" (default)** instead of stopping silently whenever Gemini phrases a handoff differently from a hardcoded regex. Auto-Continue now keeps continuing across turns until Gemini explicitly signals completion (`Tout est termine` / `All done` / `[REBOUND_DONE]` / `0 remaining`), asks a blocking user choice or owner-only question (shown as **`Ask`** on the pill), hits stagnation/oscillation, or reaches the `maxConsecutive` cap. You can switch back to **Only on continue cues** anytime in the cockpit drawer.
- **Broader Handoff Cue Detection & Send Fallback**: added recognition for natural FR/EN cues such as `Au prochain continue :`, `prochain message/prompt`, `N clips/etapes/fichiers restants`, `il reste ...`, `next continue/turn`, and `N ... remaining` (excluding zero/negated forms like `0 restants` or `aucune action restante`), extended the Send button wait window to 1,200 ms, and added an `Enter` fallback if a Send click does not clear the composer.

**Technical**:
- Updated `extensions/aistudio-bridge/autocontinue.js` (`AUTOCONTINUE_VERSION` `3.21.1`, `DEFAULT_CONFIG.continueMode = 'until_done'`, `hasBlockingUserQuestion`, expanded `hasExplicitContinueCue` and `hasExplicitCompletionCue`, `classifyTurnState` `needs_user_input` / `until_done_active`, `Ask` pill badge, drawer **Continue mode** selector, `submitPrompt` 1,200 ms Send wait + `Enter` fallback), `extensions/aistudio-bridge/manifest.json`, and `test-aistudio-bridge.js`.

## [3.21.0] - 2026-12-08

### Improved

**Plain words**:
- **Streamlined 3-Tab Navigation (Session Integrated into Studio)**: removed the standalone **Session** top-level tab (`Alt+1..3` now covers **Projects**, **Studio**, **Settings**). Live permissions, session KPIs, running jobs, and connected AI sessions now live in a slide-over **Controls** drawer directly inside **Studio** (with an active/warning status dot on the topbar button). Recent agent calls are accessible directly in the Studio **Activity** inspector via a **Feed | Calls** toggle, and **Undo all** sits in the **Changes** inspector sub-bar. Embed widgets (`kpis`, `permissions`, `calls`) remain fully supported.
- **Cleaner Projects Page**: moved the add/launch folder form into a collapsible **+ Add project** drawer (auto-opened when your project list is empty), separated search/filter/sort into a compact toolbar (hidden when fewer than 2 projects exist), and decluttered project cards by grouping secondary actions (Session & Controls, Restart, Settings, Open folder, Rename, Autostart, Pin/Unpin, Remove) into a `⋯` **More actions** menu while keeping primary actions (`Copy link`, `Studio`, `Stop` / `Start`, `Sandbox`) and `★` / `↻ auto` badges visible at a glance.
- **Scroll Preservation & Version Alignment**: prevented scroll jumps when project cards or settings re-render, promoted the release series to minor version **`3.21.0`** (consolidating the feature additions accumulated since `3.20.0`), and synced all published documentation headers and the extension manifest to `3.21.0`.

**Technical**:
- Updated `interface/index.html`, `interface/app.js`, `interface/app.css`, `interface/textes.json` (`ORDRE_ONGLETS`, `ouvrirSeanceTiroir`, `setActiviteVue`, `ouvrirAjoutProjet`, `fermerMenusCartes`, `getScrollPanneauActif`/`restaurerScrollPanneau`/`preserverScrollPanneau`, `.proj-header`/`.proj-toolbar`/`.proj-add-drawer`, `.perm-more-pop`, `.studio-seance-drawer`, `.insp-subbar`, and modular embed widget rules).
- Synced versions to `3.21.0` across `package.json`, `publish.json`, `rust/Cargo.toml`, `extensions/aistudio-bridge/manifest.json`, `extensions/aistudio-bridge/autocontinue.js`, and all 7 published docs (`README.md`, `LISEZ-MOI.txt`, `README-WINDOWS.txt`, `LLM-GUIDE.md`, `llms.txt`, `GUIDE-AGENT-bac-a-sable.md`, `extensions/aistudio-bridge/README.md`).

## [3.20.10] - 2026-12-08

### Improved

**Plain words**:
- **Multi-Browser CDP Diagnostics & Gemini Web Visibility**: renamed the integration tab to **Google AI Studio & Gemini Web** and added a live multi-browser diagnostic card for all supported Chromium browsers (**Chrome, Brave, Edge, Vivaldi, Chromium**). Each browser displays **CDP ready** (with port) or **CDP off** along with a 1-click **Copy URL** button for its exact `chrome://` / `brave://` / `edge://` / `vivaldi://inspect/#remote-debugging` address. Attached tabs are now badged by service (**AI Studio** vs **Gemini Web**), and a 1-click **Open Gemini Web** button was added alongside Compare, Build, and Live.
- **General-Purpose Default Auto-Continue Prompt + Optional Dev Preset**: changed the default Gemini Web Auto-Continue prompt to be neutral for any workflow (writing, research, analysis, or code) instead of assuming Git/tests/commits, and added a **Default prompt style** selector (`General (default)` | `Dev / Code`) in the cockpit drawer. Synced `extensions/aistudio-bridge/manifest.json` version to `3.20.10`.

**Technical**:
- Updated `interface/app.js` (`renderBrowserDiag`, `inspectUrlForBrowser`, service-badged `renderAttachedTabs`, `gemini` surface button), `interface/app.css` (`.aistudio-cdp-pill`, `.aistudio-inspect-url`, `.aistudio-tab-chips`, `.aistudio-tab-chip`, `.aistudio-win-prof.gemini`), `interface/textes.json` (FR/EN keys), `rust/src/aistudio.rs` (`open_surface_tab` `"gemini"` route), `extensions/aistudio-bridge/autocontinue.js` (`AUTOCONTINUE_VERSION` `3.20.10`, `promptPreset: 'general' | 'dev'`, drawer selector), `extensions/aistudio-bridge/manifest.json`, and `test-aistudio-bridge.js`.

## [3.20.9] - 2026-12-08

### Improved

**Plain words**:
- **Auto-Continue Preserves & Appends Chat Bar Text (`autocontinue.js`)**: when Auto-Continue is enabled and there is text typed in the Gemini Web chat bar, it no longer skips or overwrites your draft. Instead, it keeps the default continuation prompt and appends your chat bar message at the end (while waiting briefly if you are mid-keystroke and preventing duplicate pastes of stale auto-continue prompts). Also triggers cleanly when text is already in the chat bar as you turn Auto-Continue ON or typed while Gemini is streaming, improves multiline Quill editor verification (`normalizeForCompare` + `<p>` line fallback), adds `mat-icon[fonticon="send"]` fallback for Send buttons, and recognizes French `"vas-y"` continuation cues.

**Technical**:
- Updated `extensions/aistudio-bridge/autocontinue.js` (`AUTOCONTINUE_VERSION` `3.20.9`, `isStaleAutoContinueText`, `mergePromptWithComposerDraft`, `composerDraftArmed`, `lastComposerInputAt` 1800 ms typing pause guard, `lastSubmittedPrompt` dedup, `innerText` multiline reading in `getEditableText`, whitespace-normalized `execCommand('insertText')` check + multiline `<p>` fallback in `setEditableValue`, `mat-icon` send button fallback, `"vas-y"` cue) and `test-aistudio-bridge.js`.

## [3.20.8] - 2026-12-08

### Improved

**Plain words**:
- **Smoother Studio & Multi-Studio Animations**: upgraded the live agent cursor trajectory to 12 sub-pixel Bezier steps (eliminating polygonal motion on long curved jumps), added a concentric double-ring click ripple and mode-tinted cursor glow, added a crisp leading laser edge with sub-pixel glide to the editor reading scan beam, turned deleted diff lines into a smooth slide-and-collapse transition (instead of an abrupt pop-out on removal), restored lightweight GPU-composited micro-transitions across activity feed entries, terminal blocks, file tree items, diff stats, folder reveals, and map nodes, and switched the live-editing top sweep bar to GPU `transform` animation while honoring `prefers-reduced-motion`.

**Technical**:
- Updated `interface/app.js` (`animerTrajectoireCurseur` 12-step sub-pixel quadratic Bezier frames, `animerDefilementLecture` sub-pixel `ed-scan-beam` positioning, `ondeClic`/`ondeClicTuile` 460 ms ripple lifecycle) and `interface/app.css` (`.ed-scan-beam::after`, `.agent-onde::after`, `.agent-fleche` mode-tinted drop-shadow, `.agent-curseur.clic`, smooth `@keyframes efface` collapse on `#ed-code` and `.multi-tile-code`, punchier `@keyframes ligne-ecrite` & `.curseur` glow, GPU `flux-direct` sweep on `.en-edition-live`, restored `transform` micro-animations on `entree`, `secoue`, `stats-pop`, `neuf`, `parti`, `fil-entree`, `term-entree`, `ed-code-entree`, `dossier-revele`, `map-node-pop`, and updated `@media (prefers-reduced-motion: reduce)`).

## [3.20.7] - 2026-12-08

### Added

**Plain words**:
- **Auto-Accept `Allow` / `Autoriser` Tool Prompts in Gemini Web (`autocontinue.js`)**: while Auto-Continue is enabled on a tab, it now automatically detects and clicks tool/MCP permission prompts (`Allow`, `Allow once`, `Allow for this chat`, `Always allow`, `Autoriser`, `Autoriser une fois`, `Autoriser pour cette discussion`, `Toujours autoriser`, `Approve`/`Approuver`, plus context-gated `Confirm`/`Accepter`/`Run`) even mid-turn while Gemini is still streaming, without consuming `consecutiveCount`. Includes strict exclusions for cookies/GDPR/privacy banners, browser hardware prompts, and destructive chat/account dialogs, per-button anti-double-click protection, a safety cap (`maxAutoAllows: 40`), a live `Allow` pill badge, and a drawer toggle (`Auto-accept Allow / Autoriser prompts`, ON by default when Auto-Continue is enabled).

**Technical**:
- Updated `extensions/aistudio-bridge/autocontinue.js` (`AUTOCONTINUE_VERSION` `3.20.7`, `isAllowButtonLabel`, `isNonToolPermissionContext`, `isToolPermissionContextText`, `hasRefusalSiblingButton`, `findAllowButton`, `classifyTurnState` `click_allow` priority ahead of `isGenerating`, `clickAllowAfterSettle`, `clickedAllowButtons` `WeakMap`, drawer toggle, `Allow` pill state) and `test-aistudio-bridge.js`.

## [3.20.6] - 2026-12-08

### Fixed

**Plain words**:
- **Isolated Swarm Worker Worktrees (P0)**: Swarm workers launched with Git worktrees now each get their own dedicated MCP session with server-managed worktree isolation (`<repo>/.rebound-worktrees/<slug>` on `rebound/session-<slug>`), preventing parallel tabs from overwriting the main checkout; stopping the Swarm closes those MCP sessions (`DELETE /mcp`) so clean worktrees are cleaned up automatically while dirty/committed work is preserved.
- **Gemini Web Auto-Continue Reliability (`autocontinue.js`)**: recognized natural FR/EN remaining-work handoff blocks (`Restant a executer`, `prochaine relance`, `Reste a faire`, `Remaining to execute`) across a wider 2,600-char tail window so Auto-Continue no longer stays `Idle` on numbered handoff lists; prevented duplicate Extension+CDP mounts across JS worlds (`rebound-autocontinue-takeover` + `documentElement.dataset`), switched Quill composer writes to Selection+`execCommand('insertText')` with non-empty & streaming guards so prompts are never left duplicated in the composer while Gemini streams, required DOM text stability across `settleMs`, preserved `consecutiveCount` across non-final pauses, preserved focus while typing in the drawer, restricted `Enter` counter resets to the chat composer, and scoped `Continue` / `Yes, Please` button detection away from earlier turns.
- **Hardened AI Studio Power Suite & Routing**: added an MV3 `MAIN`-world `telemetry-main.js` bridge with streaming `getReader()` parsing so Extension mode captures live token telemetry; rejected malformed native Function Calling JSON instead of silently running tools with `{}` (and passed `hadParseError` to Dynamic Thinking); stripped empty `project: ""` fields; added Angular Material `<mat-select>` support for Thinking Level; deduplicated concurrent service-worker MCP handshakes; and enforced strict multi-project routing without ambiguous or inverted substring matches.

**Technical**:
- Updated `rust/src/aistudio.rs` (`tab_session_overrides`, `prepare_swarm_project_endpoint`, per-tab MCP sessions for Swarm workers with `DELETE /mcp` cleanup in `CloseSwarmTabs`, strict `resolve_project_id`, updated unit tests), `extensions/aistudio-bridge/telemetry-main.js` (new MV3 `MAIN`-world fetch tee), `extensions/aistudio-bridge/manifest.json`, `extensions/aistudio-bridge/power.js` (`parseNativeFunctionCallBlock`, `applyRunSettingsProfileDom` `<mat-select>`, streaming `installPassiveNetworkTelemetry`), `extensions/aistudio-bridge/content.js` (`hadParseError`), `extensions/aistudio-bridge/background.js` (`connectPromise` dedup, strict `resolveTargetProject`), `extensions/aistudio-bridge/autocontinue.js` (`3.20.6` cues, drawer focus guard, composer-only reset, turn-scoped buttons), `publish.json`, `.gitignore`, and `test-aistudio-bridge.js`.

## [3.20.5] - 2026-12-08

### Fixed

**Plain words**:
- **Fixed Ctrl+K Command Palette Layout & Scrolling**: fixed a CSS flexbox bug where `.palette-item` rows (which inherit `overflow: hidden` from global `button`) were vertically crushed instead of scrolling inside `#palette-list`; removed the unintended 12 px gaps inherited from `.film-modal`, anchored the palette near the top of the window so it stops jumping while filtering, disabled global button scale/glow artifacts on palette rows, made the `Commands / Files` pill clickable to switch modes, toggled close on repeated `Ctrl+K` / `Ctrl+P`, restored previous focus on Escape, and stopped mouse hover from triggering scroll jumps.

**Technical**:
- Updated `interface/app.css` (`.palette-fond` top-anchored alignment, `gap: 0` on `.palette-modal`, `flex: 0 0 auto` on `.palette-head`/`.palette-foot`/`.palette-group`/`.palette-item`, `min-height: 0` on `.palette-list`, `min-width: 0` on `.palette-head input[type=search]`, suppressed button hover shadow & active scale on `.palette-item`), `interface/index.html` (`palette-fond` + clickable `<button id="palette-mode-pill">`), and `interface/app.js` (toggle on repeated shortcut, clickable mode pill, `scroll=false` on `mouseenter`, focus restore, 60-item cap).

## [3.20.4] - 2026-12-08

### Changed & Fixed

**Plain words**:
- **Reorganized Settings Page (2-Column Category Navigation)**: replaced the long single-column Settings stack with a clean 2-column layout (sticky left category sidebar collapsing to horizontal tabs on narrow screens + focused content column) organized into 7 logical categories (**General & Interface**, **Connection & Security**, **Sandbox & Engines**, **AI, MCP & Tools**, **Automation & Data**, **Updates & Debug**, **Danger Zone**) plus an **All sections** view.
- **Decluttered Header & Dedicated Maintenance Card**: moved quick presets/project cloning into **Connection & Security**, stripped utility buttons out of **Appearance & interface** into a dedicated **Maintenance, backup & shortcut** card under **Automation & Data**, and isolated the red **Factory Reset** card at the bottom in **Danger Zone**.
- **Smarter Search, Essential View Hint & Project Scope Parity**: search and "Overridden only" now scan across all categories with a clear summary banner, per-category override counters appear directly in the sidebar when editing a project, Essential view shows how many advanced settings are hidden with a 1-click reveal button, and Config folder / Debug / Maintenance / Factory Reset cards now properly hide in per-project scope and participate in Settings search.

**Technical**:
- Updated `interface/index.html` (`#reglages-layout`, `#reglages-nav`, `#reglages-contenu`, `#carte-profils-rapides`, `#carte-maintenance`, `#reglages-search-banner`, `#reglages-advanced-banner`, `data-reg-cat` & flex `order`), `interface/app.js` (`SETTINGS_GROUP_META`, `STATIC_SETTINGS_CARDS`, `selectSettingsCategory`, `majNavigationReglages`, updated `filtrerReglages`, `ouvrirOnglet('credits')`, update dot `#reglages-nav-upd-dot`), `interface/app.css` (2-column grid, sticky nav, responsive `<=920px` tabs, compact density, light-theme `bankdash` contrast), and `interface/textes.json` (21 balanced FR/EN keys).

## [3.20.3] - 2026-12-08

### Added & Fixed

**Plain words**:
- **Quick 1-Click `ON` / `STOP` Toggle on the Gemini Auto-Continue Pill**: you can now turn Auto-Continue **ON** directly from the floating pill (green `ON` button, symmetric to the red `STOP` button) without opening the drawer, and see the live short state (`Live`, `Check`, `Sent`, `Idle`, `Done`, `Watch`) + hover tooltip explaining why it waited or paused.
- **Fixed Missed End-of-Stream & Broader Continuation Cues**: added a lightweight 850 ms heartbeat active **only while Auto-Continue is ON** so Stop-to-Send attribute changes and late confirmation buttons (`Yes, Please`) are never missed after streaming ends; added natural FR/EN continuation prompts (`On continue ?`, `Shall we continue?`, `Tu veux que je m'en occupe ?`) and clean hot-upgrade replacement of the injected widget on already-open tabs.

**Technical**:
- Updated `extensions/aistudio-bridge/autocontinue.js` (`AUTOCONTINUE_VERSION`, `formatPillSummary`, `.toggle-mini` `ON` button + `.state-tag` pill badge, enabled-only `watchTimer` heartbeat in `connectObserver`/`disconnectObserver`, `__reboundAutoContinueUnmount` hot-upgrade cleanup, extended `hasExplicitContinueCue`, and `change` event + 700 ms Send wait in `submitPrompt`) and `test-aistudio-bridge.js`.

## [3.20.2] - 2026-12-08

### Fixed

**Plain words**:
- **Fixed Google AI Studio Rerun Loop & Composer Submit**: stopped the AI Studio bridge from clicking a chat turn's **Rerun this turn** button instead of the bottom **Run** button (`findRunButton` now searches the composer first in strict priority order, excludes chat turns/sidebars/disabled buttons/Rerun/Regenerate/Settings/Stop, waits up to 1.2 s for large results, and falls back to `Ctrl+Enter` if Angular ignores the click).
- **Fixed Wrong-Project Routing & First-Turn Swallowing**: single-project presets now explicitly include `"project"` in instructions and auto-fill missing `"project"` from the active tab's `REBOUND_MCP_META` / preset; unknown explicit project names now return an error (and trigger fresh project discovery) instead of silently running on another open project; transitioning from `/prompts/new_chat` to a saved prompt ID no longer marks the live first turn as already seen.
- **Hardened AI Studio Power Suite & Multimodal Waiting**: `attachImagesToComposer` now waits for the real composer Run button, native Function Calling widget detection ignores thought blocks and nested duplicates, seed prompts are delivered once per tab (`sessionStorage`), and passive network telemetry skips already-used bodies.
- **Improved Gemini Web Auto-Continue (`autocontinue.js`)**: now detects and clicks follow-up confirmation buttons (`Yes, Please`, French polite `Oui` variants, and safe bare `Yes`/`Oui` outside feedback/modals) while still stopping when a task is marked complete, recognizes English/French action-confirmation prompts (`Want me to apply...`, `Tu veux que j'applique...`), evaluates the current last turn immediately when toggled ON, and preserves turn 1 when `/app` saves to `/app/<id>`.

**Technical**:
- Updated `extensions/aistudio-bridge/protocol.js` (`isDisallowedRunButtonMeta`, `isNewAiStudioChatSaveTransition`, explicit `"project"` in single-project `buildSystemInstructions`), `extensions/aistudio-bridge/content.js` (`findRunButton`, `findStopButton`, `submitPromptToAiStudio`, `resolveDefaultProjectName`, `scanLatestTurn` `new_chat` guard, `deliverPendingSeedPrompt` once-guard), `extensions/aistudio-bridge/power.js` (`findNativeFunctionCallWidgets`, `installPassiveNetworkTelemetry`), `extensions/aistudio-bridge/background.js` & `rust/src/aistudio.rs` (`resolve_project_id` / `resolveTargetProject` strict matching + scoped `SET_CHAT_TITLE`), `extensions/aistudio-bridge/autocontinue.js` (`isConfirmButtonLabel`, `findConfirmButton`, `click_confirm`, `isNewChatUrlTransition`, `hasExplicitContinueCue`, `setEnabled` last-turn unlock), `test-aistudio-bridge.js`, and Rust unit tests.

## [3.20.1] - 2026-12-08

### Changed & Fixed

**Plain words**:
- **Streamlined, Up-to-Date Documentation (`3.20.1`)**: rewrote and deduplicated all 7 published docs (`README.md`, `LISEZ-MOI.txt`, `README-WINDOWS.txt`, `LLM-GUIDE.md`, `llms.txt`, `GUIDE-AGENT-bac-a-sable.md`, `extensions/aistudio-bridge/README.md`) around a single clear role per file, covering all additions through `3.20.0` (AI Studio Power Suite, multimodal `read_file`, Gemini Web Auto-Continuation, 3-step Factory Reset, `rules.autoApproveRequests`, custom config dir, Debug mode) and fixing outdated versions, tab names, and Windows installer log paths (`%LOCALAPPDATA%\rebound-mcp\installation.log`).
- **Removed Stale AI Studio Button Hints**: updated CDP connection error messages and Settings help text (FR/EN) that still referenced the removed "Open AI Studio window (1-click)" button to point to `rebound-mcp aistudio --launch`.

**Technical**:
- Updated `rust/src/aistudio.rs` (missing-CDP error hints) and `interface/textes.json` (`cfg.aistudio_auto_approve.help` FR/EN).
- Replaced redundant prose across `README.md`, `LISEZ-MOI.txt`, `README-WINDOWS.txt`, `LLM-GUIDE.md`, `llms.txt`, `GUIDE-AGENT-bac-a-sable.md`, and `extensions/aistudio-bridge/README.md`.

## [3.20.0] - 2026-12-08

### Added

**Plain words**:
- **AI Studio Power Suite (all 7 levers unlocked)**:
  - **Native Function Calling**: sync multi-project Gemini Function Calling JSON declarations directly into AI Studio in 1 click (or copy fallback), plus hybrid detection & inline response filling for native AI Studio function call widgets alongside `<rebound_call>`.
  - **Live Context & Token Telemetry**: passive non-intrusive capture of AI Studio token usage (`promptTokens`, `outputTokens`, `thoughtsTokens`, `totalTokens`), model version, and `finishReason`, displayed as a live context-pressure gauge in both the AI Studio cockpit and the Rebound dashboard (with 60% / 80% alerts).
  - **Repo Context Pack + Clean Tab Branching**: 1-click secret-free `.md` Context Pack generator (respects `.gitignore`, excludes `.env`/secrets, prioritizes `AGENTS.md`/`README.md`/manifests/entrypoints) attached straight to the AI Studio composer, plus 1-click **Branch Tab** that opens a fresh AI Studio tab pre-seeded with a clean handoff summary and `compactOldToolResultsText` helper.
  - **Full Multimodal Loop (Video, Audio, PDF, Images + Studio Media)**: `read_file` now attaches audio (`.mp3`, `.wav`, `.ogg`, `.m4a`, `.flac`), video (`.mp4`, `.webm`, `.mov`), and `.pdf` files in addition to images, and the AI Studio cockpit adds a 1-click **Studio Media** button to attach the latest Studio H.264 recording or capture.
  - **Agent Run-Settings Profiles & Dynamic Thinking**: 1-click profiles (**Architect**, **Fast Exec**, **Analyst**, **Multimodal**) configuring AI Studio's Run Settings (Thinking, Google Search, URL Context, Code Execution, Function Calling) plus optional **Dynamic Thinking** that automatically boosts Thinking on errors and lowers it on smooth edit streaks.
  - **Multi-Tab Swarm + Git Worktrees + Compare Reviewer**: launch parallel AI Studio Worker tabs from either the cockpit or Rebound dashboard, each optionally backed by an isolated `.claude/worktrees/rebound-swarm-*` git branch, plus an optional side-by-side **Compare** reviewer tab and 1-click **Stop Swarm**.
  - **Build / Apps & Live Surfaces**: 1-click launchers for AI Studio **Compare**, **Build / Apps**, and **Live (Stream Realtime)** tabs, plus **Sync Build Code -> Local** writing file-tagged generated code safely through `write_files` (with full `undo_change` safety).

**Technical**:
- Added `extensions/aistudio-bridge/power.js` (profiles, `suggestThinkingLevel`, `parseUsageTelemetry`, `parseDomTokenCounter`, `evaluateContextHealth`, `buildHandoffPrompt`, `compactOldToolResultsText`, `parseNativeFunctionCallBlock`, `extractBuildExportFiles`, `detectAiStudioSurface`, `parseLiveVoiceTrigger`, `buildSwarmWorkerPrompt`, `buildCompareReviewPrompt`, and DOM helpers), wired into `manifest.json`, `publish.json`, `content.js`, and `rust/src/aistudio.rs` (`EMBED_POWER_JS`).
- Extended `rust/src/tools.rs` (`multimodal_media_mime_for_path`, `attach_media`), `rust/src/mcp.rs` (`audio` and binary `resource` MCP content blocks), `extensions/aistudio-bridge/protocol.js` (`extractMcpMedia`, `buildGeminiFunctionDeclarationsForProjects`), and `extensions/aistudio-bridge/background.js`.
- Extended `rust/src/aistudio.rs` (`TelemetrySnapshot`, `SwarmWorkerInfo`, `CdpControlCmd`, `build_repo_context_pack`, `collect_latest_studio_media`, `create_swarm_worktree`, `spawn_swarm_via_ctrl`, `GET_GEMINI_SCHEMA` multi-project, `BUILD_CONTEXT_PACK`, `GET_LATEST_STUDIO_MEDIA`, `REPORT_TELEMETRY`, `OPEN_HANDOFF_TAB`, `OPEN_COMPARE_TAB`, `OPEN_SURFACE_TAB`, `SPAWN_SWARM`, `STOP_SWARM`, `SYNC_BUILD_FILES`), `rust/src/ui.rs` (`aistudio-open-surface`, `aistudio-swarm-spawn`, `aistudio-swarm-stop`), `interface/app.js`, `interface/app.css`, `interface/textes.json` (FR/EN), `test-aistudio-bridge.js`, and Rust unit tests.

## [3.19.0] - 2026-12-08

### Added & Changed

**Plain words**:
- **Factory Reset (3-step red DANGER confirmation)**: added a high-visibility red **DANGER — Factory Reset** card in **Settings** locked behind 3 successive red DANGER confirmation steps (including checkbox + `RESET` / `REINITIALISER` keyword unlock) that cleanly disconnects browser bridges, stops all running MCP servers, wipes all rebound-mcp config/tokens/history/logs/sandbox config/custom data-dir pointers, and leaves project code folders untouched.
- **Google AI Studio System Instructions Presets (pick projects & clear Create vs Update)**: you can now pick exactly which active projects (one, several, or a subset) to include in each preset before injecting, see a clear pre-click plan (**UPDATE EXISTING** vs **CREATE NEW** + currently active AI Studio profile), and get real post-save DOM verification feedback. Removed the redundant "Open AI Studio window (1-click)" button in favor of attaching directly to the selected browser.
- **Gemini Web Auto-Continuation (modular CDP & extension engine)**: attaching your browser now also injects a lightweight, opt-in (**OFF by default per tab**) auto-continuation cockpit on `gemini.google.com` with state detection (generating / Continue button / truncated block / open checklist / tool-turn limit cue / transient error with bounded retries / completion), stagnation & oscillation loop guards, instant **STOP** button, and live log.
- **Anti-spam Chrome CDP fix**: stops immediately when Chrome's remote debugging approval dialog is rejected or times out, caps `DevToolsActivePort` reconnect attempts with exponential backoff (4 s to 30 s), and keeps an approved WebSocket connection open passively when no AI Studio / Gemini tab is open yet.

**Technical**:
- Added `factory_reset_in_dir` & `perform_factory_reset` in `rust/src/config.rs`, `POST /api/factory-reset` + `validate_factory_reset_payload` in `rust/src/ui.rs`, and the 3-step red DANGER modal/card in `interface/index.html`, `interface/app.css`, `interface/app.js`, and `interface/textes.json` (FR/EN).
- Added `filterSelectedProjects` and `planInstructionAction` in `extensions/aistudio-bridge/protocol.js`, exposed `toolsByProject`/`instructionsByProject` in `background.js`, and upgraded `extensions/aistudio-bridge/content.js` with per-preset project chips, Create/Update preview, and post-save DOM verification; removed `bLaunch` / `aistudio_launch_btn` from `interface/app.js` and `interface/textes.json`.
- Added `extensions/aistudio-bridge/autocontinue.js` (modular adapter architecture starting with `gemini.google.com`), registered it in `extensions/aistudio-bridge/manifest.json` and `publish.json`, and updated `rust/src/aistudio.rs` with `CdpTargetKind`, `classify_cdp_target_url`, `EMBED_AUTOCONTINUE_JS`, anti-spam CDP backoff (`is_cdp_handshake_rejection`, `cdp_reconnect_delay_secs`), and Rust/Node unit tests (`test-aistudio-bridge.js`).

## [3.18.1] - 2026-12-08

### Changed

**Plain words**:
- **Much faster & smoother Google AI Studio bridge**: auto-turns chain up to ~5x faster (180 ms stability check, 120 ms turn delay, instant Run click as soon as enabled), read-only tool arrays run in parallel in Direct CDP mode, CDP browser discovery and project handshakes run concurrently, and the AI Studio page uses far less CPU when idle or streaming.
- **Smarter batch truncation, JSON recovery & safe long calls**: large `batch_read` results now expand up to 110k characters for single results and use section-aware water-fill truncation so small files in the middle of a batch never disappear; unescaped newlines/tabs, invalid regex backslash escapes (e.g. `\s`), and stray AI Studio `code JSON` headers inside `<rebound_call>` blocks are repaired automatically; HTTP tool timeout raised from 20 s to 180 s with no unsafe write replay after timeout and automatic `/mcp/[REDACTED]` token scrubbing on errors.
- **Cleaner AI Studio UI & opt-in auto-inject**: auto-inject is now off by default, browser lists group Chromium windows by family instead of duplicating Chrome windows, and active projects are driven directly by rebound-mcp.

**Technical**:
- Updated `extensions/aistudio-bridge/protocol.js` (`tryParseJsonLoose` with `stripTrailingCommasOutsideStrings`, `repairJsonStringLiterals` for raw control chars & invalid escapes, and `code JSON` header stripping, `truncateBatchSections` water-fill budgeting, dynamic `formatToolResults` cap, compact `compactToolLine` omitting auto-injected `idempotency_key`, and `buildInstructionConfig` / `doesInstructionMatchConfig`).
- Updated `extensions/aistudio-bridge/content.js` & `background.js` (O(1) idle turn skip, pre-clone stop check, combined CSS selectors, stripping `.material-symbols-outlined` / code headers, dedicated stability timer, 120 ms `turnDelayMs`, `knownVersion` state diffing, `autoInject: false` default, and streamlined instructions card).
- Updated `rust/src/aistudio.rs` (concurrent `JoinSet` CDP discovery, parallel `/api/dashboard` + MCP `initialize`/`tools/list`, parallel read-only `EXECUTE_CALLS`, TTL project cache with `stateVersion`, non-blocking `SET_CHAT_TITLE`, slice-cursor `WsReader`, 180 s tool timeout with no write replay on timeout, `sanitize_mcp_error` token redaction, and `truncate_batch_sections`); updated `interface/app.js`, `interface/textes.json`, `.github/workflows/ci.yml`, and expanded `test-aistudio-bridge.js` & Rust unit tests.

## [3.18.0] - 2026-12-08

### Added

**Plain words**:
- **Agents can look at images**: `read_file` on a `.png`, `.jpg`, `.gif` or `.webp` file now returns the picture itself (as an MCP image) instead of failing on binary content, up to `rules.imageMaxBytes` (8 MB by default). Clients that show tool images to the model (Claude, Google AI Studio through the bridge) can now see screenshots, renders and photos from the project.
- **Google AI Studio bridge attaches tool images**: images returned by a tool are attached to the reply in the AI Studio composer (paste, then drop, then the page's file input, stopping at the first that works) instead of being replaced by an `[image: …]` placeholder; if no way works, the reply says so in words.

**Technical**:
- Added `image_mime_for_path` and `attach_image` in `rust/src/tools.rs` (read_file branch, `rules.imageMaxBytes` in `rust/src/config.rs`, `icon::base64_encode` made public), `call_tool_rich` and `extract_mcp_images` in `rust/src/aistudio.rs` (`images` field on `EXECUTE_CALLS` replies), `extractMcpImages` in `extensions/aistudio-bridge/protocol.js` (used by `background.js`), and `attachImagesToComposer` in `extensions/aistudio-bridge/content.js`; covered by Rust unit tests and `test-aistudio-bridge.js`.

## [3.17.1] - 2026-12-08

### Added

**Plain words**:
- **Open Browser Window & Profile Identification + "Show" Button**: in **Integrate -> Google AI Studio**, rebound-mcp now lists every open Chrome/Edge/Brave/Vivaldi window with its browser profile name, active tab title, and CDP port, shows profile names directly in the target browser selector, explains when multiple windows share the same Chromium instance, displays attached AI Studio tabs, and adds a 1-click **Show** button to bring any window to the front.
- **Automatic AI Studio Instruction Profile Naming**: when injecting Rebound tools into Google AI Studio, the bridge now automatically selects or creates the System Instructions profile using the connected project name (single or multi-project), fills the profile name, saves it, and updates it automatically when the active project changes.

**Technical**:
- Added `discover_open_browser_windows`, `enrich_endpoints_with_windows`, `AttachedTabInfo`, `focus_window`, and `focus_browser_window_blocking` in `rust/src/aistudio.rs`, wired `aistudio-focus` in `rust/src/ui.rs`, and extended `/api/aistudio/status` with `openWindows` and `attachedTabList` (covered by Rust unit tests and `test-rust.js`).
- Added `buildInstructionProfileName` in `extensions/aistudio-bridge/protocol.js` and `ensureSystemInstructionProfile` in `extensions/aistudio-bridge/content.js` (covered by `test-aistudio-bridge.js`), plus UI window list and focus controls in `interface/app.js`, `interface/app.css`, and `interface/textes.json`.

## [3.17.0] - 2026-12-08

### Added

**Plain words**:
- **Smart Request Auto-Approval (`rules.autoApproveRequests`)**: choose between `off` (manual), `safe` (auto-approves read-only external tools, safe non-sensitive folders, local MCP server discovery, and declared tasks while holding write tools, ad-hoc tasks, and read-only overrides), or `session` (auto-approves remaining session requests while still enforcing blocked paths and deny rules), with live draining of pending requests.
- **Persistent Multi-Tab Google AI Studio Bridge & Target Browser Selection**: pick the target browser (`auto`, Chrome, Brave, Edge, Vivaldi, Chromium, or `port:NNNN`), keep injection active across all open/new `aistudio.google.com` tabs and page reloads/new chats, auto-reconnect in the background when enabled, and optionally auto-approve the browser "Allow remote debugging?" dialog (`aistudio.autoApproveCdpPrompt` / `--auto-approve-prompt`) during connection handshakes.
- **Multi-Client Experience Across UI, Guide, Installer & Docs**: generalized labels, setup links, and guides across Claude, Gemini, ChatGPT, Mistral Le Chat, Cursor, VS Code, and Codex.

**Technical**:
- Added `should_auto_approve_request`, `decide_auto_session`, and `drain_auto_approvable` in `rust/src/tools.rs`, `normalize_auto_approve_mode` in `rust/src/config.rs`, live `/api/settings` and `/api/mcp-reglage` handling in `rust/src/server.rs` and `rust/src/ui.rs`, `reglages/donnees.ps1`, and UI controls/badges in `interface/index.html`, `interface/app.js`, and `interface/textes.json`.
- Updated `rust/src/aistudio.rs`, `rust/src/main.rs`, `rust/src/ui.rs`, `extensions/aistudio-bridge/content.js`, and `interface/app.js` for browser discovery/matching (`discover_installed_browsers`, `endpoint_matches_browser`), `Target.setDiscoverTargets` multi-tab attachment, reconnection loop, stale `DevToolsActivePort` / non-web target filtering, `DOMContentLoaded` mount safety at `document_start`, and opt-in UI Automation prompt approval (`build_windows_cdp_approver_script`).

### Fixed

**Plain words**:
- **Windows PowerShell 5.1 `SHA256SUMS.txt` Verification**: decoded `byte[]` responses from `Invoke-WebRequest -UseBasicParsing` as UTF-8 and stripped UTF-8 BOM before checking release SHA-256 digests.

**Technical**:
- Updated `Download-NativeBinary` in `installer/installer.ps1` and expanded `test-rust.js` coverage (`autoApproveRequests`, `aistudio-prefs`, and `autoApproveCdpPrompt`).

## [3.16.0] - 2026-12-07

### Added

**Plain words**:
- **Google AI Studio Direct Bridge (Zero-Extension + MV3 Extension + Gemini CLI)**: connect rebound-mcp directly to `aistudio.google.com` with 1 click via local Chromium DevTools discovery (Chrome, Edge, Brave, Vivaldi — no API key, no browser extension required), or optionally via the bundled Manifest V3 Chrome/Edge extension (`extensions/aistudio-bridge/`) and Gemini CLI integration tabs in **Integrate**.
- **Customizable Configuration & Data Directory**: choose where rebound-mcp stores its config, history, and logs during installation, in Step 1 of the 4-Step Setup Guide, in **Settings**, or per-process via `--config-dir` / `REBOUND_MCP_HOME` — with writability validation, automatic fallback, and 1-click file migration.
- **Built-In Debug Mode & Transparent Error Diagnostics**: toggle verbose diagnostics in **Settings** (`debug.log` with 5 MB rotation and automatic `[REDACTED]` masking of tokens and secrets), while `WARN`/`ERROR` entries and per-project `serve-<port>.log` stderr tails are always captured and surfaced in UI error messages.

**Technical**:
- Added `rust/src/aistudio.rs` (local CDP discovery across `DevToolsActivePort` and loopback ports, native RFC 6455 loopback WebSocket bridge with `Runtime.addBinding`, multi-browser active-tab priority, and `rebound-mcp aistudio --launch`), `/api/aistudio/status`, and actions `aistudio-launch` / `aistudio-connect` / `aistudio-disconnect`; added `extensions/aistudio-bridge/` MV3 bridge and `chrome-extension://` / `moz-extension://` `/mcp` origin allowlist in `rust/src/server.rs` and `server.js` (keeping web/admin routes blocked with HTTP 403).
- Added `data_dir_pointer_file`, `portable_pointer_file`, `set_process_data_dir_override`, `set_custom_data_dir`, and Windows retry/copy fallback in `write_atomic` (`rust/src/config.rs`), aligned with `server.js` (`resolveEasyMcpHome`), `reglages/donnees.ps1`, and `/api/data-dir`.
- Added `rust/src/debug_log.rs` (`set_debug_runtime_enabled`, `sanitize_debug_text`, `read_serve_log_tail`), `/api/debug`, and child `stderr` log capture in `rust/src/ui.rs`.

### Fixed

**Plain words**:
- **Hardened Windows, Linux & macOS Installers**: changed the default Windows install path from `%LOCALAPPDATA%\BacASable` to `%LOCALAPPDATA%\rebound-mcp`, verified write access with automatic fallbacks before writing logs or binaries, added interactive install/config folder selection, skipped unnecessary repo copying in native Direct mode, hardened `INSTALLER.cmd` PowerShell lookup and exit codes, and added `CONFIG_DIR` / writability checks to `install.sh`.
- **Setup Guide Step 4 & Subprocess Isolation**: prevented Step 4 from closing with a false "started" confirmation when adding a project fails (showing the exact server error instead), stripped `REBOUND_MCP_*` environment variables from child shell jobs, and fixed narrow 2-row top-bar breakpoints that hid version/Guide pills.
- **AI Studio Runaway-Loop Guard & Version Badge Cache**: added an active streaming watchdog in the AI Studio bridge that automatically clicks Stop (EN/FR) when a model repeats `</rebound_call>` or hallucinates `<rebound_results>`, added single-block JSON array support in `<rebound_call>`, and invalidated stale `update-check.json` caches whenever the running binary version changes so the version pill and update badge always stay accurate.

**Technical**:
- Refactored `installer/installer.ps1` (`Test-WritableDir`, `Ensure-WritableDir`, SHA-256 verification, synchronized OS `data-dir.txt` and portable `rebound-home.txt` pointers across fallbacks), `INSTALLER.cmd`, and `install.sh`.
- Added `detectRunawayLoop` and JSON array call parsing in `extensions/aistudio-bridge/protocol.js`, bilingual `findStopButton` + streaming loop watchdog in `extensions/aistudio-bridge/content.js`, and version-aware cache freshness (`cache_is_fresh_for`) in `rust/src/updater.rs` + top-bar `#brand-version` sync in `interface/app.js`.
- Updated `appliquerChoixGuide` in `interface/app.js`, top-bar `@container` rules in `interface/app.css`, `strip_easy_mcp_env` in `rust/src/jobs.rs`, and `killAndWait` / `rmTemp` process cleanup in `test-rust.js`.

## [3.15.3] - 2026-12-07

### Added

**Plain words**:
- **Live Studio Animations & Intra-Line Diffs**: file edits now highlight exact changed tokens inside each line (`diff-seg-add` / `diff-seg-del`), show an active editing glow while tools are in flight, animate new editor tabs, pulse the Preview tab on reload, and flash distinct feedback on file creation, deletion, undo, and move.
- **Multi-Studio Animation Parity**: fixed pre-rendered Rust diff decoding (`o.t` vs `o.type`) in Multi-Studio tiles and added animated file-tree unfolding, parallel read bursts, live terminal command typing, and visual feedback for `ext`, `web`, and `meta` events.
- **MCP Approval & Blocking Alerts**: rebound-mcp now sends native OS notifications (Windows Toast, macOS Notification Center, Linux `notify-send`), flashes the taskbar, plays a subtle Web Audio chime (toggleable via **Alerts & sound**), and monitors all running instances in the background even when minimized to tray — warning on pending MCP authorizations, tunnel errors, long-running tool calls, consecutive errors, or mid-burst stalls on the AI website (plus an optional **Agent-site watcher** userscript in **Integrate**).

**Technical**:
- Added `opType`, `opText`, `diffIntraLigne`, `marquerPlagesHtml`, and `enrichirOpsDiffIntra` in `interface/scene-logique.js`, plus raw removed-line text `"x"` in `rust/src/scene.rs` (`pre_render_event`).
- Added `send_os_notification` / `escape_toast_xml` in `rust/src/platform.rs`, `POST /api/notify` and `poll_background_alerts()` in `rust/src/ui.rs`, and `UserEvent::NotifyAttention` / `UserAttentionType` handling in `rust/src/native_ui.rs`.

### Fixed

**Plain words**:
- **Zero-Jump Top Bar**: converted `.barre` to a strict 1-row / 2-row CSS Grid with progressive container-query breakpoints so dynamic status pills (`1 active`, `funnel`) never push the top bar onto a 3rd line.
- **Multi-Studio Diff Rendering**: fixed missing red/green diff styling and typing animations in Multi-Studio when using `pre=1` pre-rendered scene events.

**Technical**:
- Replaced `flex-wrap` on `.barre` with a deterministic CSS Grid and locked heights/nowrap rules on `.studio-topbar`, `.studio-multi-controls`, `.onglet-editeur`, `.onglet-actions`, and `.multi-tile-head` in `interface/app.css`.

## [3.15.2] - 2026-12-07

### Fixed

**Plain words**:
- **Cross-tab layout stability**: locked the top bar, margins, and viewport shell across all tabs (`Projects`, `Studio`, `Session`, `Settings`) and moved vertical scrolling inside non-Studio panels so switching tabs never shifts the layout.

**Technical**:
- Updated `html`, `body`, `main`, `.barre`, and `.panneau` rules in `interface/app.css` to keep shell geometry consistent across views.

## [3.15.1] - 2026-12-07

### Added

**Plain words**:
- **Persistent Top-Bar Projects Menu & Version Badge**: the active project selector is now always available from the top bar on every tab, lists all running projects with 1-click **Copy MCP link** buttons, and sits alongside a permanent `v3.15.1` version pill.
- **Editable Multi-Studio Layout & Solo Parity**: choose custom column counts (`Auto / 1 / 2 / 3 / 4`), drag project tiles to reorder them, cycle individual tile width (`↔`) and height (`↕`), reset with 1 click, and enjoy matching visual styling with Solo Studio.
- **Cleaner Studio Display Menu**: moved pane toggles (`Files`, `Terminal`, `Inspector`), the **Zone minimap** toggle (so a dismissed minimap can always be re-enabled), and **Video recording** start into the **Display** menu; removed the redundant **Expand** button.

**Technical**:
- Replaced `#select-instance` with `#btn-instances-menu` / `#instances-menu-pop` and `#brand-version` across `interface/index.html`, `interface/app.js`, `interface/app.css`, and `interface/textes.json`.
- Compacted `#sessions-pilules` into a single-line `Agents (N)` dropdown with mutual exclusion, viewport clamping, and clean stacking contexts across all menus and modals.
- Added Multi-Studio layout persistence (`studio_multi_cols`, `studio_multi_order`, `studio_multi_spans`) and drag-and-drop tile reordering.

### Fixed

**Plain words**:
- **CI & macOS reliability**: fixed `/api/project-icon` symlink path matching on macOS (`/var` vs `/private/var`), ignored `rust/target` artifacts in `test-langue.js`, and silenced cross-platform Rust compiler warnings.
- **Top bar & Studio layout stability**: prevented narrow/medium top bars from clipping right-hand controls, fixed long Inspector tab truncation, and moved `#film-modal` to the document root so it never renders behind the top bar.

**Technical**:
- Canonicalized paths in `is_allowed_project_icon_dir()` (`rust/src/ui.rs`), excluded `target/` in `test-langue.js`, and added `#[cfg_attr(not(target_os = "windows"), allow(unused_mut))]` in `rust/src/tools.rs`, `rust/src/mcp_hub.rs`, and `rust/src/tunnel.rs`.

## [3.15.0] - 2026-12-07

### Added

**Plain words**:
- **Unthrottled Live Studio — Spatial Minimap & Multi-Root Tree**: when an agent leaves the project folder (shared `@` folders, host PC paths with jail disabled, web fetches, or Computer Use / external MCP tools), Studio now reveals a compact spatial minimap (`Project <-> Host PC <-> Web <-> Desktop / MCP`) with crossing animations and dynamically unfolds **Shared (`@`)** and **Outside project (PC)** branches inside the file tree, populated with explored directory entries.
- **Adaptive Live Preview**: replaced the static HTML-only preview with a multi-source monitor (`Auto / Capture / Server / File / HTML`) that automatically switches between live Computer Use / browser captures (with animated `[x, y]` click pins), detected local dev servers (`localhost:<port>`), contextual file previews (Markdown, formatted JSON, images & SVG), and static HTML pages.
- **Unthrottled Burst Animations & Distinct Multi-Chat Sessions**: consecutive read bursts now fan out in parallel across the tree with compressed pacing instead of snapping off animations; separate chats from the same AI client (e.g. two Gemini tabs on the same project) stay distinct with stable numbering, per-chat zone badges, and double-click local renaming.
- **Unmistakable Per-Project Settings Scope**: editing a specific project's settings now shows a slim sticky amber banner with the project name, full path, override counter, 1-click **Back to global** button, top-bar tab pill, per-group override counters, and inline `Global: <value>` reference chips on every overridden field.

**Technical**:
- Extended `rust/src/scene.rs`, `rust/src/tools.rs`, `rust/src/server.rs`, and `rust/src/ui.rs` with path zone classification (`project`/`shared`/`host`), `ext`/`web`/`meta` scene events, local dev server URL detection, capture metadata extraction, and read-only-safe `/api/scene-capture` & `/api/scene-raw` endpoints.
- Preserved distinct chat sessions per `sessionId` in `rust/src/mcp.rs` (`SessionHub::list_sessions`) with `lastTool`/`lastTarget`/`lastZone` tracking.
- Added hybrid spatial minimap, multi-root tree zones, parallel read fan-out, adaptive preview renderer, activity deduplication, chat aliases, and sticky per-project Settings banner across `interface/index.html`, `interface/app.css`, `interface/app.js`, and `interface/textes.json`.

### Fixed

**Plain words**:
- **Accurate Terminal status & Windows accents**: failed shell commands (`Exit code != 0`) now show `ERR` in red instead of green `OK`, and Windows `cmd.exe` OEM output (CP850) decodes accented characters cleanly without replacement diamonds.
- **Portrait, Square & Multi-Studio layout fixes**: fixed empty Multi-Studio editor panes when reading line ranges outside the initial chunk, hid duplicate narrow tabs in Multi mode, improved portrait tile stacking and inspector tab truncation, and kept the autonomous cursor below the live strip.
- **Settings reliability**: fixed comma-separated rule lists (`blockedCommands`, `skillDirs`, `blockedPaths`, etc.) splitting on spaces, accepted project-relative paths for `rules.instructionsFile`, prevented numeric coercion in text settings, hid global Restore when editing a project, and preserved scroll position on project auto-save.

**Technical**:
- Added `decode_shell_bytes` (UTF-8 with Windows CP850 fallback) in `rust/src/jobs.rs` and exit-code parsing in `rust/src/tools.rs`.
- Added `split_comma_list` and project-relative `rules.instructionsFile` validation in `rust/src/ui.rs`, plus unit tests in `rust/src/scene.rs` and `rust/src/ui.rs` and E2E tests in `test-rust.js`.

## [3.14.0] - 2026-12-06

### Added

**Plain words**:
- **100% Modular Widget & Dashboard Integration System**: embed any part of rebound-mcp individually (`studio`, `editor`, `terminal`, `tree`, `preview`, `activity`, `changes`, `live-strip`, `projects`, `kpis`, `permissions`, `calls`, `multi`, `doctor`, `full`) or compose multiple modules into a custom responsive grid (`?modules=kpis,activity,terminal`), with frameless (`chrome=none` / `minimal`), transparent background (`bg=transparent`), accent color, radius, density, project slug targeting (`project=<slug>`), and read-only mode (`readonly=1`).
- **Web Component `<rebound-widget>` & JavaScript SDK (`/embed.js`)**: drop a single `<script src=".../embed.js">` onto any personal site, Homarr/Homepage dashboard, or internal server to mount auto-resizing widgets and synchronize multiple separate widgets (e.g. file tree + editor + terminal) through a shared `group` attribute and bidirectional `postMessage` bridge.
- **Dashboard & Server Ready (Fixed Port, Read-Only Token, JSON/SSE API, Visual Builder)**: launch the UI server on a fixed port/bind address (`rebound-mcp ui --no-browser --port 9490 --host 0.0.0.0 --allowed-hosts ... --embed-origins ... --cors-origins ...`), generate/revoke a dedicated read-only token (which hides private MCP links and blocks all mutations with HTTP 403), consume live status via `GET /api/widgets/summary` or `GET /api/events` (SSE), and use the upgraded 3-tab **Integrate** modal with a live interactive preview and ready-to-paste templates for Homepage/Homarr, Caddy, Nginx, Tailscale Serve, Linux `systemd` / Waybar, and macOS `launchd` / SwiftBar.
- **Responsive Redesign for Small, Square & Portrait Windows**: Studio now adapts without double scrollbars on non-landscape displays and narrow embeds — tall portrait windows use a locked 100dvh split (Editor on top + tabbed dock below), narrow/square/mini windows switch to a clean single-pane tab bar, top bar items hide progressively down to `300x260`, and Multi-Studio tiles compute portrait-friendly grid ratios.
- **Linux & macOS Native Polish**: macOS `Cmd` (`⌘`) shortcuts for Studio/Palette + Window menu; Linux Wayland vs X11 clipboard priority (`wl-copy` on Wayland, `xclip`/`xsel` on X11), KDE `kdialog` priority, KDE/Dolphin `.directory` folder icon detection, hicolor `256x256` icon installation with `StartupWMClass=rebound-mcp`, Brave browser detection, native Linux/macOS font stacks, and safe tray hide on WebKitGTK.

**Technical**:
- Added `interface/embed.js` (served cross-origin at `/embed.js` with `Cross-Origin-Resource-Policy: cross-origin` and added to `publish.json`).
- Extended `rust/src/main.rs` (`Commands::Ui` CLI flags) and `rust/src/ui.rs` (`UiServerOptions`, `is_allowed_ui_host`, CORS/OPTIONS handling, dual-scope `AuthScope::Admin` / `AuthScope::ReadOnly`, `/api/widgets/summary`, `/api/events` SSE, `/api/embed/catalog`, actions `generer-jeton-lecture` / `revoquer-jeton-lecture` / `sauver-embed-config`, and `ui.*` settings fields).
- Rebuilt non-landscape/container-query layout and modular widget/composer rules across `interface/index.html`, `interface/app.css`, `interface/app.js`, and `interface/textes.json` (87 new balanced FR/EN keys).
- Hardened Linux/macOS behavior in `rust/src/icon.rs`, `rust/src/platform.rs`, `rust/src/native_ui.rs`, and `install.sh`; added unit tests in `rust/src/icon.rs` and `rust/src/ui.rs`, plus full E2E coverage in `test-rust.js`.

## [3.13.0] - 2026-12-06

### Added

**Plain words**:
- **Universal Command Palette (`Ctrl+K`) & File Quick-Open (`Ctrl+P`)**: press `Ctrl+K` (or click the top bar button) to start/stop/restart any project, copy its MCP link, jump to Studio or per-project Settings, toggle Read-only or Shell live, switch language, run Health Check, or download a backup. Press `Ctrl+P` (or type `@`) to open any file in the project tree on demand.
- **Richer Project Cards**: each project card now shows its custom folder icon (from `desktop.ini` or project favicon/logo), live Git branch badge (`⎇`), 1-click **Restart (`↻`)**, in-place **Rename link (`/slug`)** with live preview, 1-click **Pin favorite (`★`)**, and a direct **Session** button.
- **Native OS Drag & Drop & Dynamic System Tray**: dropping one or multiple folders (or files) directly onto the desktop app window now receives full OS paths via native WebView drag-and-drop (single folder fills the launch bar; multiple folders batch-add to Projects). The system tray tooltip dynamically shows active project counts/names, and its menu adds **Open Studio**, **Start all projects**, and **Stop all projects**.
- **Studio, Session & Settings Power-User QoL**: closable Studio file tabs (close button & middle-click), on-demand tree file opening, **Copy path** and **Open in system editor** buttons, `Alt+↑/↓` diff hunk jumping and `Alt+D` Diff/Code toggle, live **Terminal search & Errors-only filter**, batch **Allow all (session) / Deny all** controls for stacked access requests with a dynamic `⚠ (N)` window title badge, **Undo all** changes in reverse order, **Export filtered call log (JSON)**, built-in **Health Check (Doctor)** modal, and 1-click token-free **Config Backup & Restore**.

**Technical**:
- Added `/api/project-icon`, `/api/doctor`, `/api/config-backup`, `/api/config-restore`, `/api/mcp-annuler-tout`, `redemarrer-permanente`, `renommer-permanente`, `ouvrir-fichier`, `read_git_branch()`, and tray helpers (`tray_status_summary`, `start_all_permanent_from_tray`, `stop_all_permanent_from_tray`) in `rust/src/ui.rs`.
- Wired `wry::WebViewBuilder::with_drag_drop_handler`, periodic dynamic tray tooltip updates, and new tray menu items (`Open Studio`, `Start all`, `Stop all`) in `rust/src/native_ui.rs`.
- Added Command Palette, Rename modal, Doctor modal, Backup/Restore, closable editor tabs, terminal filter, batch access bar, dynamic window title, and 90 new balanced FR/EN keys across `interface/index.html`, `interface/app.js`, `interface/app.css`, and `interface/textes.json` (1,384 keys total).
- Added unit tests in `rust/src/ui.rs` (`read_git_branch_handles_branch_detached_and_worktree`, `strip_sensitive_backup_fields_removes_tokens`) and E2E tests in `test-rust.js`.

## [3.12.4] - 2026-12-06

### Added

**Plain words**:
- **Default rebound-mcp logo & project folder icon on web clients**: web AI clients and browsers connecting to an MCP endpoint now receive the default `rebound-mcp` logo automatically, or the connected project folder's custom icon when present (via Windows `desktop.ini` or standard icon files like `favicon.*`, `icon.*`, `icone.*`, `logo.*`), both on public icon routes and in MCP `serverInfo.icons` (`initialize`).

**Technical**:
- Added `rust/src/icon.rs` (wired in `rust/src/main.rs`, `rust/src/mcp.rs`, `rust/src/server.rs`, and `publish.json`) and equivalent icon resolution + public routes + `serverInfo.icons` in `server.js`, with unit tests in `rust/src/icon.rs` and E2E tests in `test-rust.js`.

## [3.12.3] - 2026-12-06

### Fixed

**Plain words**:
- **Stable UI layout during live activity**: prevented the top bar, Studio command bar, live strip, editor/terminal headers, and Multi-Studio grid from jumping or reflowing when agent badges, status labels, or scrollbars appear and disappear, while preserving full responsiveness across any window size and aspect ratio.

**Technical**:
- Switched `.barre` and `.zone-studio` to geometry-driven CSS container queries (`topbar` and `studio`) with single-row non-wrapping bands, absolute positioning for `#badge-studio`, fixed-width opacity fade for `.live-dots`, constant heights for `.direct-studio:empty` (`34px`) and `.multi-tile-direct` (`32px`), `tabular-nums` on dynamic counters, and `scrollbar-gutter: stable` on `.studio-multi-grid.multi-scroll` in `interface/app.css`.
- Memoized `appliquerGeometrieMulti()` in `interface/app.js` using border-box dimensions (`getBoundingClientRect()`) and added topology (`+8%`) and Bento aspect-ratio (`1.04`/`1.18`) hysteresis to eliminate `ResizeObserver` / scrollbar oscillation.

## [3.12.2] - 2026-12-06

### Added

**Plain words**:
- **Project list sorting**: added a persistent sort selector in the *My projects* header (*Active first*, *Name A -> Z*, *Name Z -> A*, *Port*, *Added order*) and removed the redundant *Recent folders* chip bar and autocomplete list (pinned folders remain).

**Technical**:
- Added `#tri-projets` in `interface/index.html`, `projTri` sorting logic in `interface/app.js`, `.select-compact` styles in `interface/app.css`, balanced FR/EN keys in `interface/textes.json`, and `projectsSort` in `ALLOWED_UI_PREFS` (`rust/src/ui.rs`).

### Fixed

**Plain words**:
- **Permanent projects no longer get stuck unable to start**: live MCP servers no longer lose their `admin-<port>.json` tracking file on transient dashboard timeouts, self-heal their tracking file if removed, and recover orphaned `rebound-mcp` / `easy-mcp` processes holding a project port while safely refusing ports owned by unrelated apps.

**Technical**:
- Guarded `admin-<port>.json` cleanup in `rust/src/ui.rs` (`list_running_instances`, `handle_ui_mcp`) with `is_process_alive(pid)` and `listening_pid(port)`, added a 10s self-healing admin file heartbeat guarded by `shutting_down` in `rust/src/server.rs`, added `is_rebound_mcp_process` in `rust/src/platform.rs`, and replaced fire-and-forget spawns with verified `start_permanent_instance` / `stop_permanent_by_port` (plus E2E tests in `test-rust.js`).

## [3.12.1] - 2026-12-05

### Added

**Plain words**:
- **Zero-friction AI setup (`doctor` & `init`)**: added `rebound-mcp doctor [--json]` to inspect the machine and current config (engines, real Tailscale Funnel status, Cloudflare, `ffmpeg`, OCR, interactive desktop, desktop shortcut, permanent projects, and suggested `nextSteps`), plus a single idempotent `rebound-mcp init` command to configure engine, tunnel, trust mode, language, tray icon, project folders, read-only rules, desktop shortcut, and autostart in one shot.
- **1-click desktop shortcut & Tailscale Funnel check in the Guide**: added a **Create desktop shortcut** button (Windows `.lnk`, Linux `.desktop`, macOS `.command`) in Setup Guide step 4 and *Settings -> Appearance*, a non-destructive Tailscale Funnel readiness check (`verifier-tunnel`) with direct login/activation link in step 3, and quick links to Gemini / *Integrate* in step 4.
- **Native Windows binary download & smoother defaults**: `installer/installer.ps1` now offers an optional SHA-256 verified download of `rebound-mcp-windows-x64.exe` from GitHub Releases and sets comfortable defaults (`trustMode: "undoable"`, `ui.trayIcon: true`). Updated `README.md`, `LLM-GUIDE.md`, `llms.txt`, `README-WINDOWS.txt`, `LISEZ-MOI.txt`, and `GUIDE-AGENT-bac-a-sable.md` with clear *No-AI (3 min)* and *With AI (`doctor --json` + `init`)* paths.

**Technical**:
- Added `Command::Doctor` and `Command::Init` in `rust/src/main.rs` backed by `build_doctor_report` in `rust/src/sandbox.rs`, `check_tailscale_funnel_status` in `rust/src/tunnel.rs`, and `create_desktop_shortcut` / `desktop_shortcut_path` in `rust/src/platform.rs`.
- Wired UI actions `creer-raccourci` and `verifier-tunnel` in `rust/src/ui.rs` and `interface/` (`index.html`, `app.js`, `app.css`, `textes.json`), extended `installer/installer.ps1` and `bac-a-sable/construire-paquet.ps1`, and added E2E coverage in `test-rust.js`.

## [3.12.0] - 2026-12-05

### Added

**Plain words**:
- **Works with or without Docker**: added a dedicated Direct mode (`moteur: "none"`) and automatic engine detection (`moteur: "auto"`), plus a helpful fallback dialog if you click Sandbox when no container engine is ready (launch in Direct mode, switch to a detected alternative, or open the Guide).
- **Alternative container engines**: full support for **Podman** (auto-starts `podman machine` and qualifies short image names), **nerdctl** (Rancher Desktop / Lima / containerd), and **any Docker-compatible custom CLI** (`moteur: "custom"` + `binaireConteneur`, e.g. `finch`), alongside Docker (Docker Desktop / OrbStack / Colima), native Linux `bubblewrap`, and Windows WSL2 + `bubblewrap` (with 1-click setup in the UI).
- **Built-in 4-step Setup Guide (replayable anytime)**: opens automatically on first launch (`onboardingDone`) and can be replayed anytime via the **Guide** button in the top bar or Settings: scans your machine's engines & tunnels, lets you pick Direct mode or your sandbox engine, configures Cloudflare / Tailscale Funnel / Local tunnel + confirmation comfort, and launches your first folder.
- **Clearer Settings**: added an **Essential / All settings** toggle, reorganized into 5 plain-language groups (*Connection & tunnel*, *Security & permissions*, *Sandbox & engines*, *AI rules, Skills & integrations*, *Automation & Drive*) with group descriptions, a live machine engine diagnostic panel with 1-click switching, and automatic hiding of fields irrelevant to the selected engine or tunnel.
- **Bilingual Windows & Unix installers + refreshed docs**: `INSTALLER.cmd` / `installer/installer.ps1` now prompts for English / French at startup, detects Docker reliably across PATH, Rancher Desktop, Scoop, Chocolatey, and the Windows Registry (plus Podman, nerdctl, WSL2, and Tailscale), supports Direct mode without Docker, and lets users continue at their own risk on non-fatal warnings. `install.sh` now detects runtimes and supports English/French output. Updated `README.md`, `README-WINDOWS.txt`, `LISEZ-MOI.txt`, `LLM-GUIDE.md`, `llms.txt`, `GUIDE-AGENT-bac-a-sable.md`, and `bac-a-sable/config.exemple.json`.

**Technical**:
- Generalized `SandboxSpec::Docker` to `SandboxSpec::Container { engine, container, cli_bin }` across `rust/src/jobs.rs`, `rust/src/sandbox.rs`, `rust/src/server.rs`, and `rust/src/supervisor.rs`; added `normalize_sandbox_engine`, `resolve_container_cli`, `qualify_image_for_engine`, `detect_environment` (`GET /api/env`), `pick_auto_engine`, and UI actions `verifier-bac` and `installer-wsl`.
- Updated `spawn_permanent_instance` and `start_sandbox` to honor the effective project/global `tunnel` setting (`cloudflare`, `funnel`, or `none`) instead of unconditionally forcing Tailscale Funnel.
- Added `onboardingDone` and `settingsView` to `ALLOWED_UI_PREFS` in `rust/src/ui.rs`, added `niveau`/`groupeCle`/`groupeAide` metadata to `/api/config`, and updated `reglages/donnees.ps1` and `interface/textes.json` (1,269 balanced FR/EN keys).

### Fixed

**Plain words**:
- **Never copy a broken MCP link**: every Copy MCP link button (top bar, project card, clickable preview, Session KPI, Integrate modal, and tray) now refuses to copy when a project is stopped or when its tunnel (Tailscale Funnel route or Cloudflare URL) is down or still starting, and disables itself with a clear reason.
- **Themed scrollbars & live Studio animations**: styled scrollbars match every UI theme, live multi-project tool pills and running terminal blocks keep ticking smoothly without resetting CSS animations, and read-line highlights reveal progressively as the reading beam passes.

**Technical**:
- Added `resolve_verified_mcp_link` and `pick_exact_or_first` in `rust/src/ui.rs`, returning `lienValide` / `linkReady` / `linkValid` across `/api/mcp`, `/api/snippets`, `lien`, `lien-permanente`, and `copy_active_mcp_link` (plus `localMcpUrl`/`localSseUrl` in `rust/src/server.rs` and `EASY_MCP_TAILSCALE` override in `rust/src/tunnel.rs`).
- Added unit tests in `rust/src/sandbox.rs` and `rust/src/ui.rs` (64 total) and E2E checks in `test-rust.js` (90 total) covering `/api/env`, `onboardingDone`/`settingsView`, custom container CLI overrides, local link verification, and link copy refusal for stopped projects and dead Funnel routes.

## [3.11.0] - 2026-12-05

### Added

**Plain words**:
- Added universal 1-click **Computer Use & Browser** presets (`cua-driver`, `playwright`, `playwright-chrome`, `chrome-devtools`, and `windows-mcp` on Windows) in **Settings -> External MCP servers**, always added in `ask` mode with automatic binary readiness checks and an interactive desktop / OCR status badge.
- Added automatic screenshot capture saving (`~/.easy-mcp/captures/`, capped at the 40 newest) and local OS OCR (`rules.ocrExternalImages`, Windows WinRT OCR or `tesseract`) that extracts readable text with clickable `[x,y]` coordinates for web AIs that strip raw MCP `image` blocks, plus an optional `rules.passExternalImages` toggle for vision-capable MCP clients.
- Expanded external MCP discovery to scan Gemini config files (`~/.gemini/config/mcp_config.json`, `~/.config/gemini/mcp_config.json`) and Hermes YAML configs (`$HERMES_HOME` / `~/.hermes` and profiles), and added non-interactive desktop session warnings (Windows Session 0 / headless Linux).
- Streamlined the test suite (faster active polling, dynamic test ports, isolated test homes, removal of brittle internal-name checks, and fault-injection verification) while adding end-to-end Rust coverage for `batch`/`batch_read`, `ext_call` + `preToolHook`, capture rotation, and OCR TSV parsing.

**Technical**:
- Extended `rust/src/mcp_hub.rs` with `computer_use_presets`, `computer_use_preset_config`, `computer_use_presets_ui`, `parse_yaml_mcp_servers`, Gemini/Hermes config scanning, pure-Rust base64/image dimension parsing, bounded `~/.easy-mcp/captures/` persistence, and local OS OCR (`run_local_ocr` / `local_ocr_engine_name` / `call_tool_with_options`).
- Wired `execute_tool_rich` and optional image forwarding in `rust/src/tools.rs` and `rust/src/mcp.rs`, added `has_interactive_desktop` / `windows_session_id` in `rust/src/platform.rs`, and resolved relative `rules.instructionsFile` paths against the active `project_root` in `rust/src/mcp.rs`.
- Added the `installer-preset-mcp` action, `computerUsePresets`/`computerUseEnv` payloads, and `ocrExternalImages`/`passExternalImages` settings across `rust/src/ui.rs`, `reglages/donnees.ps1`, `interface/index.html`, `interface/app.js`, and `interface/textes.json` (1,128 balanced FR/EN keys).

### Fixed

**Plain words**:
- Relative `rules.instructionsFile` paths now resolve from the opened project folder instead of the server's working directory.

**Technical**:
- Updated `server_instructions` in `rust/src/mcp.rs` to check `project_root.join(p)` for relative `rules.instructionsFile` paths before falling back to the process working directory.

## [3.10.0] - 2026-12-04

### Added

**Plain words**:
- Full end-to-end per-project settings: every project can override security toggles, rules, external MCP servers, LSP servers, host tasks, tunnel mode, call budget, worktree isolation, and Linux sandbox parameters while inheriting global defaults for everything else.
- Added a dedicated **LSP servers (`code_intel`)** section in Settings (global & per-project) with PATH auto-detection, one-click customization, live test, and toggle/revert controls.
- Added persistent semantic code intelligence (`code_intel` LSP tool: diagnostics, definitions, references, hover, symbols) with automatic `didChange` updates and `PATH` auto-detection.
- Added per-session Git worktree isolation (`--worktree-isolation` / `worktreeParSeance` / `/api/worktrees`) so parallel AI sessions edit the same repo without stepping on each other.
- Added a lightweight **WSL2 + bubblewrap (`wsl-bwrap`)** Linux sandbox engine that runs without Docker Desktop (`sandbox check-wsl` / `setup-wsl`, `--sandbox-wsl`).
- Added optional local network (`allowPrivateNetwork`), secret file (`allowSecretFiles`), host Git (`allowUnsafeHostGit`), persistent `skipJail` unlocks, and an **Unrestricted** preset.

**Technical**:
- Extended `rust/src/config.rs`, `rust/src/server.rs`, `rust/src/tunnel.rs`, `rust/src/sandbox.rs`, `rust/src/tools.rs`, `rust/src/mcp.rs`, `rust/src/ui.rs`, `interface/`, and `server.js` so `POST /api/settings`, `POST /api/set-tunnel`, `POST /api/access-requests/decide` (`approved_always`), `POST /api/set-project`, Funnel `portFunnel`, sandbox overrides (`projects.<path>.sandbox`), live `budgetAppelMs`/`worktreeIsolation` sync, non-permanent `/api/mcp` override badges, and Node `server.js` parity all resolve and persist per-project cleanly.
- Added `rust/src/lsp.rs` (`LspHub`, `code_intel`, UI CRUD/test actions `importer-lsp`/`enregistrer-lsp`/`basculer-lsp`/`supprimer-lsp`/`tester-lsp`), `rust/src/worktree.rs` (`WorktreeManager`), and `wsl-bwrap` execution/probes across `rust/src/jobs.rs`, `rust/src/sandbox.rs`, and `bac-a-sable/` (`installer-wsl.ps1`, `boite.ps1`, `allumer.ps1`, `eteindre.ps1`).
- Added version-parity verification across `package.json`, `rust/Cargo.toml`, and `publish.json` in `test-couches.js`, plus expanded unit and E2E coverage in `rust/src/`, `test-rust.js`, and `test-durci.js`.

## [3.9.1] - 2026-12-03

### Added

**Plain words**:
- Added a complete English AI agent delegation guide (`LLM-GUIDE.md`), a compact `llms.txt` index, and ready-to-paste delegation prompts in `README.md`.

**Technical**:
- Added `LLM-GUIDE.md` and `llms.txt` covering installation modes, `~/.easy-mcp/config.json` schema (`rules`, `tasks`, `postToolHook`, `mcpServers`, `projects`), connected-LLM operating rules (`batch_read`, `apply_patch`, `idempotency_key`, `plan_manage`, `ext_search`/`ext_call`), and troubleshooting; registered both in `publish.json` and linked from `README.md`.

### Fixed

**Plain words**:
- Permanent folders no longer flash a false "tunnel down" badge right after starting, and slow/offline networks no longer delay Funnel startup.
- Checking Tailscale Funnel status on Windows no longer flashes a hidden console window.

**Technical**:
- Decoupled the 24h update check into its own Tokio task in `rust/src/ui.rs`, added a 10 s startup tunnel grace window (`perm_started_at`, `is_in_tunnel_grace`, `schedule_funnel_refresh`) with unit test coverage, and added `CREATE_NO_WINDOW` (`0x0800_0000`) + error logging to `refresh_funnel_routes`.

## [3.9.0] - 2026-12-02

### Added

**Plain words**:
- Multi-Project Studio grid (`Solo` / `Multi`, `Ctrl+M`) with adaptive layouts (`Auto`, `Columns`, `Rows`), live per-project tiles, contextual tool cursor shapes, global/zone progress indicators, and server-persisted Studio/tab/filter preferences.
- Agent Harness v1: idempotent write/execution retries (`idempotency_key`), server-side call recovery (`get_recent_calls`), `postToolHook` feedback in Settings, atomic multi-file `apply_patch`, persistent session planning (`plan_manage`), interactive job stdin (`interact_job`), typed shell-free project tasks (`run_task` v2), live MCP Resources, and progressive external MCP server proxying (`ext_search`, `ext_call`).

**Technical**:
- Added `rust/src/harness.rs` (idempotency cache, `get_recent_calls`, `postToolHook`, unified multi-file `apply_patch` with single undo entry, `plan_manage`, and MCP Resources `resources/list` + `resources/read`) and `rust/src/mcp_hub.rs` (stdio/HTTP external `mcpServers` gateway behind `ext_search` and `ext_call` with `auto`/`ask`/`deny` policy enforcement).
- Extended `rust/src/jobs.rs`, `rust/src/tools.rs`, `rust/src/config.rs`, and `rust/src/mcp.rs` with `interact_job` stdin/EOF streaming, typed parameter validation (`string`, `enum`, `path`, `bool`, `number`) on `run_task`, and `rules.postToolHook` configuration (`interface/textes.json`).
- Added multi-project Studio grid (`basculerVueMulti`, `appliquerGeometrieMulti`, `sonderMultiMaintenant`), contextual cursor shapes (`modeCurseurPourOutil`), frame-rate independent typing speed, progress indicators, and server-side `/api/prefs` batch persistence (`sauverPrefs`, `ALLOWED_UI_PREFS`) in `interface/` and `rust/src/ui.rs`, plus Rust-side `/api/scene-file` line windowing in `rust/src/scene.rs` (verified by `test-rust.js` 59/59, `cargo test` 29/29, and `test-scene.js`).

### Removed

**Plain words**:
- Removed legacy Slint UI templates after standardizing on the native WebView2 desktop window.

**Technical**:
- Deleted unused `rust/ui/*.slint` files after standardizing on native WebView2 (`rust/src/native_ui.rs`).

## [3.8.0] - 2026-12-01

### Added

**Plain words**:
- Native Windows desktop window (`rebound-mcp`) with system tray support that unloads the browser view to 0 MB RAM while minimized, plus one-click GitHub Releases auto-updates.
- Rules & Skills engine (`blockedPaths`, `readOnlyFiles`, `warnOnRead`, `blockedCommands`, `blockUnsafeGit`, `preToolHook`, and auto-discovered `/skill` commands) configurable directly in Settings.
- Host project tasks (`list_tasks`, `run_task`) and interactive access requests (`request_access`, `check_access_request`) with an inline Approve/Deny banner in the window.
- Unlimited permanent project folders with automatic path-based Tailscale Funnel routing and background route repair.
- Overhauled live Studio animations: color-coded multi-agent cursors with kinetic tilt, comet trails, Bezier jump arcs, double click ripples, active typing spotlight, and GPU-composited halo.

**Technical**:
- Added `rust/src/native_ui.rs` (`tao` + `wry` WebView2 with persistent geometry and tray unload), `rust/src/updater.rs` (SHA-256 verified release self-updater), `rust/src/skills.rs` (skill discovery and MCP prompts), and `AccessStore` / host tasks in `rust/src/tools.rs`, `rust/src/server.rs`, and `server.js`.
- Ported Studio line diffing, windowing, syntax highlighting (with a 2000-char guard for minified lines), and preview entry detection to Rust (`rust/src/scene.rs`, `/api/scene?pre=1`, `/api/scene-file`) with bounded text memory budgets and debounced async `scene.json` saves.
- Replaced Windows PowerShell/CLI subprocesses in `rust/src/platform.rs` with native Win32/COM APIs (`IFileOpenDialog`, Unicode `SetClipboardData`, `GetExtendedTcpTable`, and pure-Rust `PATH` lookup).
- Added 900 ms instance caching in `rust/src/ui.rs`, `trustMode` tool annotation support, and `batch_read` priority to eliminate repeated client confirmation prompts.

### Fixed

**Plain words**:
- Fixed WebView2 "Out of Memory" crashes and UI freezes during long sessions or large file diffs.
- Fixed Studio animations stalling or lagging when editing files, switching tabs, or receiving bursts of tool calls.
- Fixed sandbox shutdown accidentally cutting unrelated Tailscale Funnel routes on the same machine.

**Technical**:
- Raised WebView2 V8 `--max-old-space-size` from 32 MB to 256 MB, removed `--enable-low-end-device-mode` / `--num-raster-threads=1` / `--disable-accelerated-2d-canvas`, and switched active window memory target to `NORMAL` (`rust/src/native_ui.rs`).
- Replaced per-frame `@property --angle` / `filter: blur(14px)` CPU repaints with GPU-composited `.studio-halo` rotation and radial ambient glow, removed `content-visibility: auto` layout-measurement breaks on editor lines, eliminated synchronous `offsetWidth` reflows, delegated `#arbre` and `#reperes` click handlers, and bounded JS caches (`fichiersTouches`, `historiqueScene`, `vus`, `appelsOuverts`) with single-pass `hydraterScene()`.
- Scoped `stop_sandbox` Funnel teardown via `stop_funnel_for_local_port` (`rust/src/tunnel.rs`, `rust/src/sandbox.rs`).

## [3.7.1] - 2026-11-28

### Fixed

**Plain words**:
- The desktop shortcut no longer leaves a black console window open: the window is the only thing you see, and closing it stops everything within a minute.
- `easy-mcp sandbox start` returns as soon as the sandbox is up, even when its output is piped or captured.
- The isolation proof now checks the IPv4 address of every Tailscale device, even when Tailscale lists its IPv6 address first.
- Running the test suite no longer closes or drives the window you have open.

**Technical**:
- `platform.rs`: `hide_own_console()` (hides the console only when this process owns it alone; children share the hidden console), `stop_std_handle_inheritance()` for `sandbox start`, `visible_window_starts_with()`; `ui.rs` stops 45 s after no visible window titled like the page's `<title>` (port of `interface/serveur.ps1`); supervisor hides its startup console.
- `sandbox.rs` and `bac-a-sable/boite.ps1` probe all IPv4 `TailscaleIPs`; `interface/test-serveur.ps1` and `test-rust.js` run the UI with an isolated `LOCALAPPDATA`.

## [3.7.0] - 2026-11-28

### Added

**Plain words**:
- Added a standalone cross-platform Rust binary (`easy-mcp`) that bundles the MCP server, Studio web UI, local preview server, idle supervisor, and Docker sandbox controller into a single executable.
- Added full parallel multi-session and multi-folder support so multiple AI agents can edit files concurrently without losing updates or mixing live Studio feeds.
- Added broad web-agent compatibility (Streamable HTTP `2025-11-25`, `HEAD` probe, `POST` SSE streaming, `x-api-key`, and legacy SSE) with one-click copy buttons in the Session tab.
- Replaced the 3 fixed external read-only folder slots with an unlimited dynamic list (`@alias` + folder picker + add/remove) in Settings, with automatic hot-reload (no server restart required).

**Technical**:
- Implemented `rust/src/` (`main.rs`, `server.rs`, `mcp.rs`, `tools.rs`, `security.rs`, `history.rs`, `jobs.rs`, `preview.rs`, `scene.rs`, `tunnel.rs`, `sandbox.rs`, `supervisor.rs`, `ui.rs`, `config.rs`, `platform.rs`) with embedded frontend assets and cross-platform startup entries (Windows/macOS/Linux).
- Added dynamic `dossiers-map` field (`easy:lecture`) across `reglages/donnees.ps1`, `rust/src/ui.rs`, `interface/app.js`, `interface/app.css`, and `interface/textes.json`, mtime-cached hot-reload in both `server.js` (`getLecture()`) and `rust/src/config.rs` (`current_read_only_folders()`), plus `.bak` backup writes in `rust/src/ui.rs`.
- Added `test-rust.js` (29 end-to-end assertions including 4-agent parallel edit stress test, dynamic external folder validation, and live hot-reload), `test-compat-agents.js` (13 assertions), and `test-multisession.js` (9 assertions).

### Fixed

**Plain words**:
- Fixed IPv6 loopback host checks, nested `.gitattributes`/`.gitmodules` write blocking, symlinked `index.html` checks in preview, and Windows verbatim path prefixes (`\\?\`) when mounting folders into Docker.
- Fixed environment variable expansion when an unknown `%VAR%` precedes a valid one.
- Fixed the Rust sandbox start on Windows: the network guard no longer dies at launch (CRLF line endings in its script), and the native binary now runs every step the PowerShell scripts ran (Drive sync, project tools, Docker start, restricted container rights, isolation proof, full stop with verification).
- Fixed every file read and write being refused on Windows in the Rust server, leftover `admin-*.json` files never being cleaned up, and folders shown with a `\\?\` prefix.

**Technical**:
- `.gitattributes` forces LF on `*.sh`; the guard `Dockerfile` strips CR as a second barrier; `sandbox.rs` rebuilds the guard image on every start, waits for `/tmp/pret` and reports the guard logs on failure.
- New `rust/src/project_tools.rs` (port of `outils-projet.ps1`); `sandbox.rs` ports `boite.ps1`/`allumer.ps1`/`eteindre.ps1` (capabilities, `--init`, `no-new-privileges`, limits, env, isolation probes, rclone bisync, Docker Desktop/WSL shutdown, verification); `tailscale_bin()` and `listening_pid()` helpers.
- `security.rs` runs the stream/short-name check on the path without the verbatim prefix (as `server.js` does); `AdminRecord` fields written by `server.js` now default; `easy_mcp_home()` honors `USERPROFILE` on Windows like Node (isolated test homes); `test-rust.js` defaults to the repo-local binary and passes on Windows.
- Hardened `rust/src/security.rs`, `rust/src/preview.rs`, `rust/src/sandbox.rs`, and `rust/src/config.rs`.
- Eliminated Windows cross-compilation warnings in `rust/src/supervisor.rs` (`x86_64-pc-windows-gnu` release build verified cleanly).
