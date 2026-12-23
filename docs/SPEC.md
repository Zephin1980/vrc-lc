# VRC-LC interface specification (v2)

Status: **phases 1–5 built; rounds 2–3 of fixes and additions built** (see 9a). Last updated 2026-12-14.

This is the source of truth for the next round of interface work. Every change should name the
requirement IDs it implements (for example `Implements UI-SHELL-03`), and a requirement is done
only when its acceptance criteria hold. Changes to scope happen here first, then in code.

## 1. Goals and rules

- **Goal:** a familiar, full-featured VRChat companion on Linux, as a native Rust/Slint app.
- **Clean room:** references are screenshots of running interfaces plus the user's notes,
  described here in our own words. Never read, copy or derive anything from another app's source
  code, style sheets, assets or database files. Use our own icons, logo and wording. The README
  keeps the "not affiliated with VRChat" notice.
- **Privacy:** reference screenshots stay in a local, git-ignored folder and are never
  committed. No other players' names appear in this spec or in commits.
- **VRChat API:** endpoints follow the community API documentation. Anything not covered there is
  checked before it's built, and tested on the user's real account only after asking. All changes
  to the account (unfriend, profile edits, favorites) need an explicit user action.
- **Out of scope for now:** Charts, Tools, Direct Access, custom dashboards (including the
  "New Dashboard" button and the dashboards item from the original feature plan), third-party
  avatar search.

### Conventions
- IDs: `UI-<AREA>-<NN>`. Areas: SHELL (layout and style), PANEL (right panel), BAR (status bar),
  COMP (shared components), PAGE-<NAME> (pages), DET-<KIND> (details views), OWN (own-profile
  settings), DATA (new data VRC-LC must record or fetch).
- Each requirement has a description, acceptance criteria (AC), and its data source where it isn't obvious.
- Reference shots are named by their file in the local reference folder (e.g. *ref 5.5*).

## 2. Shell, style and shared components

### UI-SHELL-01 Three-column layout
Left menu, main page, persistent right panel (UI-PANEL), status bar along the bottom (UI-BAR). *ref 1, 2*
- AC: all three columns are visible on every page; the main page scrolls on its own; the window
  works down to 1024×640 (the right panel may narrow, text elides).

### UI-SHELL-02 Theme
Near-black background, slightly lighter rounded cards, purple accent for names, links, selected
items and active tabs; small uppercase section titles (INFO, BIO, NOTE…). Trust-rank colours for
names and rank text (e.g. Trusted purple, Known orange, User green, New User blue, Visitor grey).
Status colours: Join Me blue, Online green, Ask Me orange, Do Not Disturb red, offline grey.
- AC: colours come from one set of theme tokens (so full theme customization can be added
  later); light/dark/system setting still works, with this dark theme the default.

### UI-SHELL-03 Left menu
Icon + label entries, expandable groups, a collapse button that shrinks it to an icon rail
(remembered). Entries, in order: Feed · Friends Locations · Game Log · Player List · Search ·
Favorites ▸ (Friends, Worlds, Avatars) · Social ▸ (Friend Log, Friend List, Moderation) ·
Notifications · My Avatars · Groups · Screenshots. Bottom: Settings, Help, Collapse.
- AC: the selected entry is highlighted; collapsed rail shows icons with tooltips; replaces the
  current top tabs (Account and Settings move to Settings, Instance becomes Game Log + Player List).

### UI-SHELL-04 Zoom
Scales the whole interface 75%–200% in steps; Ctrl+plus, Ctrl+minus, Ctrl+0; shown in the
status bar; remembered.
- AC: every size follows one shared scale value, changing it live. Fallback if live zoom isn't
  possible somewhere: applies on next start (documented).

### UI-SHELL-05 Relative times
Durations and ages read as "4 years, 3 months", "16m", "54 mins"; tables show exact local dates.

### UI-COMP-01 Toolbar
Row at the top of a page: optional filter dropdown, ★ favorites-only toggle, segmented toggles,
search box, refresh, page-specific buttons. Same look everywhere.

### UI-COMP-02 Table
Sortable column headers (⇅, click to toggle), type "pill" badges, optional expandable rows, an
action column (icon buttons), horizontal scroll for wide tables, and paging: "Rows per page"
(10/20/50/100), Previous, page numbers with "…", Next.
- AC: sort and rows-per-page are remembered per table; paging works with 10 000 rows without lag.

### UI-COMP-03 Cards, pills, empty state
Rounded cards with uppercase titles; pills (release status, rank, 18+, platform, language with
flag); empty state with an icon and "No data".

### UI-COMP-04 Picture list and grid tiles
Round pictures for people and groups (with status dot for people), wide thumbnails for worlds and
avatars; tiles with a "…" menu. (Builds on the existing picture cache.)

### UI-COMP-05 Region flags and instance text
Instances read "flag World · access (Group name)" and "#instance name" where known.

### UI-SHELL-COPY-01
Copy and paste. Text boxes: Ctrl+C/X/V/A and a right-click menu (Undo, Redo, Cut, Copy, Paste,
Select all). Text that isn't clickable (details pages: names, pronouns, status, bio, descriptions,
tags, owners, info values, JSON values; Player List world info; the bell's messages) can be
selected with the mouse and copied with Ctrl+C or right-click > Copy (whole text when nothing is
selected). Clickable rows and cards keep their click and get a right-click menu instead: friends
(name, location, status message), table cells (Copy, Copy row), lists, location cards, Game Log
lines, favorite and avatar cards.

### UI-SHELL-TOAST-01 Action messages
After an action, a short message ("Joined the group.", "Couldn't load that group: …") floats
just above the status bar, centred and above any open dialog, for 6 s; clicking it closes it
early. Problems are also written to the log.

## 3. Status bar (UI-BAR)

### UI-BAR-01 Lights
In order: SteamVR (or "OpenXR" while Monado or WiVRn runs instead) · Game (with running time, e.g. "Game 2m") · Servers (whether VRChat's API
answers VRC-LC; not VRChat's public status page) · Live connection (small activity graph +
"N avg/min") · VR overlay (showing / waiting for headset / off) · Discord Rich Presence
(connected / Discord not running / off) · Game log (reading / no log). No Proxy light.
- AC: lights aren't clickable; hovering shows a tooltip with details (since when, last error,
  which log file, last event time).

### UI-BAR-02 Now playing
"▶ <video URL>", shortened, for the video playing in your instance.
- Data: game log `[AVProVideo] Opening <url>` lines (confirmed present in the user's logs);
  ignore VRChat's own menu videos on `files.vrchat.cloud`. Cleared when you leave the instance.

### UI-BAR-03 Clocks and info
Right side: local time with UTC offset, a second clock (UTC by default; clicking it opens a
searchable time-zone list, remembered as `window.clock_zone`), zoom level, VRC-LC uptime.

### UI-BAR-05 One icon everywhere
packaging/vrc-lc.svg (white speech bubble with "LC") is the only app icon: navigation-bar logo,
window icon, menu entry, tray (pixmaps drawn from the same SVG, built into the program),
desktop notifications and the VR overlay's wrist panel and pop-ups.

### UI-NOTIFY-02 Friends in your instance
From the game log while VRChat runs: "<friend> joined your instance" / "<friend> left your
instance", to the desktop and VR like every other type (UI-NOTIFY-03). Settings: `notifications.friend_joined_instance` /
`friend_left_instance`, both on by default. Friends already there when you arrive (within
20 s of your join) come as one "<name> is here" / "N friends are here" alert; the leave lines
written when you leave or change instance are ignored.

### UI-NOTIFY-03 One list of notification types, two outputs
Settings > Notifications: "On the desktop" (`notifications.enabled`) and "In VR, as pop-ups"
(`overlay.toasts`), then one list of types that applies to both. The same switches appear in
VR (wrist panel > Settings) and changes either way are saved and shown in the other.

### UI-VR-01 Wrist panel interaction and placement
- The wrist panel sits on top of the wrist by default (relative to the left controller,
  mirrored for the right) and draws above other apps' overlays (sort order 100).
- Panel style (Settings > VR overlay, `overlay.watch`): "Across the wrist" (default: its width
  runs across the wrist) or "Like a watch" (turned so text runs along the forearm toward the
  fingers, top away from you, tilted 30° toward you). Changing the style drops a moved spot.
- Your other hand presses its buttons: touch the panel (within 1.5 cm) or point at it from
  up to 35 cm and pull the trigger. Haptic buzz on each press. Pointing uses the hand's SteamVR aim ("tip") pose, falling back to the device pose. A beam shows from that hand
  while it aims toward the panel from within 60 cm (dim until it hits, ending where it hits),
  with a dot where it lands. Beam and dot are separate overlays (sort 99 / 101) placed every
  frame, so pointing never re-uploads the panel's picture (that caused flashing).
- Home view: world, clock, feed, buttons Move and Settings. Settings view: the output and
  type switches, and a 3x3 grid for where pop-ups appear. Move view: instructions + Done.
- Presses: one per 350 ms at most (trigger bounce, or a touch and a pull together, count
  once), at where you pointed ~90 ms before the press (pulling a trigger tips the controller).
- Move mode (from the panel or Settings > VR overlay "Move the panel in VR"): the panel is
  highlighted; hold the grip with your other hand within 12 cm of it, move it, let go. It
  stays attached to the wrist at the new spot (`overlay.panel_pose`). "Put the panel back on
  the wrist" clears the panel pose.
- Pop-up position: 9 presets (default bottom centre), chosen in Settings or VR; picking one
  in VR shows a sample pop-up there for 3 s. Pop-ups can't be dragged (too far away to
  reach); an old saved "custom" spot reads as bottom centre.
- Input uses SteamVR Input with an action manifest (grab = grip, press = trigger, haptic)
  and default bindings for Index, Touch, Vive and HP controllers, written to
  ~/.cache/vrc-lc/openvr-input. The app and overlay talk both ways: app→overlay on stdin
  (`OverlayMessage`), overlay→app on stdout (`OverlayEvent`).

### UI-VR-02 Overlay on OpenXR runtimes (Monado, WiVRn)
Experimental (first released in 0.1.0-beta.3).
- The overlay runs while SteamVR runs (OpenVR, as in UI-VR-01) or, when SteamVR doesn't, while
  `monado-service` (Monado, also what Envision runs) or `wivrn-server` runs. Same panel,
  pop-ups, beam, buttons and move mode.
- It joins as an OpenXR overlay session (`XR_EXTX_overlay`, placement 100: above the game's
  layers and other overlay apps', e.g. WayVR at 5) with an
  EGL OpenGL context and no window (`XR_MNDX_egl_enable`). Each overlay is a quad layer:
  the panel in the hand's grip space, pop-ups in the headset's view space, beam and dot in
  the room (stage, else local) space. The OpenXR loader and libEGL are loaded at run time,
  so neither is needed to install VRC-LC.
- Input: OpenXR actions press (trigger), grab (squeeze), grip and aim poses, haptic, with
  suggested bindings for Touch, Index, Vive, Windows Mixed Reality and the simple controller.
- It never connects when the active OpenXR runtime is SteamVR's (that would start SteamVR).
  A runtime that can't show overlays (no extension, no EGL, SteamVR set as the active runtime)
  makes the overlay stop with a reason; the Overlay light turns red with it and VRC-LC
  doesn't retry until the runtime restarts.
- AC: with no VR hardware this can only be checked against Monado's simulated headset; real
  use needs a tester on Monado or WiVRn.

### UI-BAR-04 One copy at a time
Settings > Running "Only run one VRC-LC at a time" (on by default; stored inverted as
`allow_multiple`). The running copy listens on `$XDG_RUNTIME_DIR/vrc-lc.sock`; starting
VRC-LC again sends `show`, the running copy shows/un-minimizes/focuses its window, and the
new copy exits.

### UI-BAR-05 Start at login
Settings > Running "Start VRC-LC when I log in" writes an XDG autostart entry,
`$XDG_CONFIG_HOME/autostart/vrc-lc.desktop` (`Exec=<program> --at-login`; the program is
`$APPIMAGE` for the AppImage, else the running executable), and removes it when turned off.
The file is the setting: it reads as on while the entry exists and isn't switched off
(`Hidden=true` / `X-GNOME-Autostart-enabled=false`), so the desktop's own Autostart settings
agree with it. While on, each start rewrites the entry if the program moved. Started with
`--at-login` and "Keep running in the tray" on, VRC-LC stays in the tray (the window shows
after 5 s if no tray came up); a copy already running is left alone. Not available in the
Flatpak (greyed, with a note to use the desktop's Autostart settings).

## 4. Right panel (UI-PANEL)

### UI-PANEL-01 Header
Quick search box (Ctrl+K: people, worlds, groups you know, opens details), refresh,
notifications bell (with unread count), settings.

### UI-PANEL-02 Tabs
"Friends (online/total)" and "Groups (count)". Groups tab lists your groups in rows like
friends (icon, name, code and member count, "on your profile"), opens group details.

### UI-PANEL-03 Friends sections
Collapsible sections, counts in parentheses after the name, e.g. "Join Me (2)"; favorite groups
show used/total, e.g. "Besties (12/150)". Order: Me · your favorite groups · Join Me · Online ·
Ask Me · Do Not Disturb · Active (website or app) · Offline (hidden by default).
- AC: options (favorite groups on/off, group by status, show offline, show Active) remembered;
  collapsed sections remembered; friends in a favorite group aren't repeated below.

### UI-PANEL-04 Friend row
Round picture with status dot, name in purple (rank colour optional), second line: place
("flag World · access (Group)"), "Private", "Pending Offline", or their status message.
Click opens person details.

## 5. Pages

### UI-PAGE-FEED-01
Toolbar: date-range filter (calendar from–to), ★ favorites only, toggles All / GPS / Online /
Offline / Status / Avatar / Bio (All turns the others off; any combination otherwise), search.
Table: expandable rows, Date (sortable), Type pill, User, Detail. Paging.
Clicking a row opens it (a chevron in the margin shows which are open; the name still opens the
person): GPS/Online show the full place, the world picture, how long they stayed (or "still
there") and where they were before; Offline shows how long they'd been online; Status and Bio
show the previous value (the whole bio); Avatar shows the new avatar's picture.
- Data: UI-DATA-01.

### UI-PAGE-LOCATIONS-01 Friends Locations
Toggles Online / Favorites / Active / Offline, search, card settings (gear). Grid of cards:
picture, name, status dot, status message, place at the bottom; card background is the friend's
profile art when available (see Q1).

### UI-PAGE-GAMELOG-01 Game Log
Toolbar: list/table view, ★, date range, toggles All / Player joined / Player left / Video play,
search. Grouped under collapsible instance headers (flag, world · access, date, counts of
people / friends / videos). Rows: time, type pill, join/leave icon + name (left = dimmed).
List / Table switch in the toolbar (remembered): Table is one flat, sortable, paged table of
Date, Type, Name (or video link), Friend, World · access, with the same filters.
- Data: existing history + UI-DATA-02.

### UI-PAGE-PLAYERS-01 Player List
Live view of your current instance from the game log. Header card: world picture, name, author,
release pill, download sizes, flag + instance, "players (friends) — time here", description;
right: capacity (recommended), last updated, created. Table: picture, time in instance, name,
rank, status (dot + message), badges (friend, age verified…), platform, languages (flags, ? when
unknown), bio links, your note. Sortable.
- AC: updates as people join/leave; clicking a row opens person details.

### UI-PAGE-SEARCH-01
Tabs User / World / Group, each keeping its own query and results; search box; clear button;
"Sort by last logged in" for users; Community Labs option for worlds (existing); results grid;
empty state.

### UI-PAGE-FAV-01 Favorites (Friends / Worlds / Avatars)
- Toolbar: sort dropdown, search (worlds: Name or Tag), "…" menu.
- Left column: **VRChat Favorites** (cloud icon, refresh): group cards with name, used/total,
  visibility, "…" menu (rename, change visibility); selected card has an accent edge.
- **On this computer** (local favorites, see UI-PAGE-FAV-02).
- Main: "<group> used/total", Edit Mode toggle (select several → move to group / remove), grid of
  tiles with "…" menus (people: picture, name in rank colour, status; worlds: thumbnail, name,
  author, players; avatars: thumbnail, name, author, lock if private).

### UI-PAGE-FAV-02 Local favorites
Groups kept only in VRC-LC (SQLite), unlimited, with "+ New Group"; avatar **Local History**
(avatars you've worn recently, up to 100).
- AC: always distinguishable from VRChat's groups: separate "On this computer" section, a
  computer badge instead of the cloud, a different accent edge, and "Local: name" in every
  picker; never sent to VRChat. Included in export/import.
- The ★ picker on person, world and avatar pages lists them after VRChat's groups, ticked
  ("✓ Local: name") when the thing is in them; picking one adds it there, or takes it out if
  it's already in, without touching its VRChat favorite.

### UI-PAGE-SOCIAL-01 Friend Log
Table: Date, Type (Display name, New friend, Unfriend, Trust level), User (old → new), delete
per row. Filter by type, search, paging. Replaces the friend log on today's Feed tab.

### UI-PAGE-SOCIAL-02 Friend List
One row per friend. Columns: No. (friend order), picture, name, rank, status, languages, bio links,
join count, time together, last seen, mutual friends, last activity, last login, date joined,
unfriend. Toolbar: ★, filter, search, Bulk Unfriend mode, "Load mutual friends", "Load missing
entries". Sortable, paging.
- Data: UI-DATA-03, UI-DATA-04.

### UI-PAGE-SOCIAL-03 Bulk Unfriend (two-step confirmation)
In Bulk Unfriend mode rows get checkboxes. Step 1: a review dialog listing every selected
friend, where any can still be unchecked. Step 2: a final button stating the count ("Unfriend 7
friends") that must be pressed separately.
- AC: nothing is sent before step 2; progress shown; failures listed; each removal recorded in
  the Friend Log.

### UI-PAGE-SOCIAL-04 Moderation
Your blocks and mutes: Date, Type (Block, Mute, Unmute chat…), Source, Target; delete per row
(undoes it on VRChat, with confirmation), clear, refresh, paging.
- Data: player moderations endpoint (community docs) — verify.

### UI-PAGE-NOTIFY-01 Notifications
Toolbar: filter by type, search, refresh. Table: Date, Type pill (Invite, Request invite, Friend
request, Group change, Group announcement…), User, Group, Photo (the notification's picture, else
the group's icon, looked up once per group, else the sender's), Message (invites:
flag + world · access (group)), Actions: reply, decline, delete. Paging.
- Data: notifications endpoints (existing + group notifications — verify).
- Read state is local (history `notifications.state`: new, read, done, removed): a Mark read /
  Mark unread button per row, read rows dimmed, "Mark all read" in the toolbar. Nothing is sent
  to VRChat for read.
- The bell (top right) opens a list of unread ones (VRChat's unseen, not read/answered/deleted
  here) with accept (friend requests), mark read and delete, "Mark all read" and a link to this
  page. Its badge counts the same list.

### UI-PAGE-NOTIFY-02 Notification details
Messages in the table stay on one line (line breaks become spaces). Clicking a row opens a
details window over the app: type, date and state; the title (newer notifications); buttons
for the sender and the group (open their details); an invite's world and access; the
notification's picture if it has one; the whole message, scrollable when long, including any
invite or request note. Buttons: Delete, Mark read/unread, and Decline/Dismiss and Accept/Join/
Invite them when the notification can be answered. Opening one marks it read; answering,
deleting or opening the sender or group closes the window; clicking outside closes it.

### DATA-LIVE-01 Staying current
The friends list loads at sign-in, then follows VRChat's live connection. That connection is
pinged every 30 s; if nothing comes back for 75 s (sleep, network change, a dropped link) it's
replaced, and every reconnect reloads the friends list. The list is also reloaded quietly every
10 minutes as a safety net. If a load fails (VRChat answering 502 right after a reconnect, say), it's
tried again after 30 s rather than at the next re-sync. Connects and drops are logged, and so is
a page (Feed, Game Log, Friend Log, Notifications) that can't read the history database, so an
empty page can be told apart from a failed read.
Your groups (right panel) load at sign-in and reload when VRChat reports a group event
("group-joined", "group-left", ...), on every reconnect, and with the 10-minute re-sync.


### DATA-LOAD-01 Loading speed
Loads that only read (opening a profile, world, avatar or group, its tabs, instance info,
searches) run side by side, so a slow one never holds up the next click; changes (invites,
favorites, group admin, sign-in) still run one at a time, in order. A result for a group page
you've since left, or for a search you've since replaced, is dropped. Jobs that make many
requests (loading profiles or mutual-friend counts for a list, bulk unfriend) also run in the
background, one of each kind at a time ("Already loading…" if asked again); other requests
interleave with theirs, so a click waits for at most one of their requests.
A load already under way isn't started again (pages redraw often while answers arrive; the
one answer serves them all).
API requests average at most 2 a second, but up to 8 go out together after a quiet spell, so a
page's requests leave at once; 429 answers still back off. A page shows its first answer as soon
as it arrives and fills in the rest as it comes: a group's card and Info tab appear after one
request, and its posts, members, announcement, roles, photos, events (and, for members, bans and
join requests) are then fetched together. Pictures download up to 4 at a time, starting at least
150 ms apart; saved ones are read from the disk cache 8 at a time on their own, never waiting
behind downloads. A link VRChat answers 404 for is remembered for 24 h (a marker in the cache)
and not asked again on every start. The friends list shows as soon as it arrives, with world
names from your history; names of other worlds friends are in are looked up afterwards, one after
another in a background task (first, on the account loop, they kept the friends panel empty for
~8 s; all at once, they took every request turn and held up sign-in's own requests).
Requests to VRChat share one pace (VRChat limits the account), in two lanes: what you clicked
(profiles, worlds, groups, searches) takes the next free turn; background work (sign-in loads,
re-syncs, look-ups) only takes turns nobody clicked for, so a click waits at most about a turn.
Pictures bypass the account loop both ways: picture requests go straight to the fetcher and
finished pictures straight to the app, so a busy loop (sign-in, a request waiting its turn) never
delays them. Each group load's time
is logged.
Decoded pictures kept in memory are capped at about 96 MB; past that the oldest are dropped and
reload from the disk cache when shown again. Checks for whether VRChat, SteamVR or Wine is running
remember the process once found and only re-check that one; while it isn't running, the full
process list is read at most every 3 s (writing VRChat's settings always checks afresh).
### UI-DETAIL-PIC-01 Picture viewer
On a person, world, avatar or group page, clicking the banner (or big picture) or the round
icon opens it over the details panel: as large as fits (at most twice its real size), title
"<name> · banner / profile picture / icon", close with ×, Esc or a click outside. The copy
already on screen shows at once; a full-size one (up to 2048 px) is fetched and swapped in.
Full-size pictures are cached on disk like the others, but not kept in memory.

### UI-TABLE-01 Tables
Columns shrink to fit (wide ones down to 55% of their width; columns of 60px or less keep
theirs); past that the columns scroll sideways with a visible scrollbar. Trailing button
columns (no title, narrow) are pinned at the right edge and never scroll out of view.

### UI-PAGE-AVATARS-01 My Avatars
Toolbar: grid/list toggle, filter, search, settings, refresh. Grid: picture, name, platform dots
(PC / Android / iOS); the avatar you're wearing is highlighted. Click opens avatar details.

### UI-PAGE-GROUPS-01 Groups and UI-PAGE-SHOTS-01 Screenshots
Keep today's features in the new style (cards, tables). Groups page: your groups as a table
(icon, name, code, members, on profile), sortable, opening group details.

## 6. Details views

### UI-DET-01 Presentation
Opens from anywhere a person, world, avatar or group is shown. Default: a large centered popup
over the dimmed window; setting: dock to the left or right instead. A breadcrumb with a back
arrow ("Person > World > Group") steps back through what you opened. Esc / click outside closes.

### UI-DET-02 JSON tab
Raw API data as a collapsible tree (objects/arrays fold to `{…}`/`[…]`), keys, strings, numbers
and booleans in different colours, long values wrap; refresh and save-to-file buttons.
For players it holds both responses: `user` (`GET /users/{id}`) and `profile`
(`GET /profile/{id}`, where bio, bio links and anything newer live), both unfolded.

### UI-DET-PERSON-01 Left column
Banner with round picture over it; name; pronouns; status dot + message; ★ (favorite group
picker) and "…" menu (invite, request invite, block/mute, unfriend, copy link…); pills: rank,
18+, friend count, platform; language pills with flags; badge icons. Cards: **Avatar Info**
(current avatar name, author, picture) and **Represented Group** (crown if owner, name, members,
icon, banner).
Only groups whose membership is public (`memberVisibility` "visible") can be represented: your
own profile's Represented Group choices list only those (plus the one shown now), and a group
page offers "Show on my profile" only for them (VRChat refuses friends-only and hidden ones).
Who can see you're a member is set on the group's page ("Visible to: Everyone / Friends /
No one", `PUT /groups/{id}/members/{you}` with `visibility`) and listed in the Groups page's
"Visible to" column.
Under it, two switches set your subscriptions: "Get the group's posts"
(`isSubscribedToAnnouncements`) and "Hear about its events" (`isSubscribedToEventAnnouncements`),
read from the group's `myMember` (on when missing, VRChat's default) and sent the same way, only
the one that changed; the switch moves at once and the group reloads to confirm.
Bio links show as site icons in the same card (X, YouTube, Twitch, Discord, Instagram, TikTok,
Bluesky, GitHub, Patreon, Ko-fi, Kick, Reddit, Steam, Facebook, music, shops, link pages; a globe
for anything else): hover shows the site and link, click opens it, right-click has Open link and
Copy link. The icons are simple line drawings made for VRC-LC, not the sites' logos.

### UI-DET-PERSON-02 Tabs
Info · Mutual Friends (others only, if they share them) · Groups · Worlds · Favorite Worlds ·
Avatars · Activity · JSON.
- **Info:** Current Instance (world; for group instances the owning group's name under it with
  a group icon, click opens the group, never the `grp_…` ID; flag + access + instance name,
  players/capacity, friends
  there and for how long, instance creator; join, invite, refresh); Bio; Note (VRChat's note on
  them, editable); Memo (local, editable); stats card (online/offline for, last seen, friended,
  time together, join count); info card (last activity, date joined, avatar cloning).
- **Groups:** total, search, sort (in-game order / alphabetical), "Own Groups n/5", "Groups
  n/200" grid.
- **Worlds / Avatars:** total, search, sort + order; grid with public/private.
- **Favorite Worlds:** sub-tab per world favorite group (used/total).
- **Activity:** period, online events, most active day, peak hours, day × hour heatmap with hover;
  for others an Online Overlap (percentage, peak overlap, exclude-hours range, overlap heatmap).
- Data: UI-DATA-03, UI-DATA-05; existing activity history.

### UI-DET-SELF-01 Your own profile
Same view with: your settings (UI-OWN), Play Time, VRChat Credits, Home World, editable bio;
Activity adds Daily Playtime chart (with daily average) and Most Visited Worlds (ranked, visits
bar, exclude home world, sort).
The Worlds and Avatars tabs list your private uploads too (`?user=me&releaseStatus=all`, as on
My Avatars); others' profiles only ever show their public ones. Private worlds read "Private".

### UI-DET-WORLD-01
Card: picture, name, author (opens person), ★, "…", release pill, download size per platform.
Info: created, last updated, capacity (recommended), author tags, More info. Local stats: last
visited, visit count, time spent. Tabs: **Instances** (public/private player counts; each
instance: flag, type and name (group instances show the group's name), join/invite/refresh, players/capacity, friends there with times,
age-gate badge) and **JSON**. Description, Memo (local).
- Data: UI-DATA-06; instances from the world record plus friends' locations.

### UI-DET-GROUP-01
Card: banner, round icon, crown + name, owner, pills (Public/Private, Open/Request/
Invite, Joined), then the languages as one wrapping line (a pill each ran wider than the column
for groups with many), "…". Details pages switch to one column (the card under a first tab)
whenever the tab row wouldn't fit beside the 300 px left column. Info: short code, members, online members, created. Local stats: last
visited, join count. Member info: visibility, joined at, roles. Tabs: Info (description,
announcement, rules), Posts, Events, Members, Photos, JSON. Existing moderation features stay.
Members and the ban list are tables like Friend List (avatar, name, joined or banned date;
sortable, paged), with a pinned button for Manage member and Unban; clicking a person opens them
with a way back to the group.
A membership button under the pills, styled like Add friend on a person's page, follows your
status and the group's join setting: Join group (open), Request to join (request), Accept invite
(invited), Cancel request (requested), Leave group (member; asks first). None for owners, banned
or blocked, or invite-only and closed groups you aren't invited to.

### UI-DET-GROUP-ADMIN-01 Running a group
What you can change follows your permissions in the group (`myMember.permissions`; the owner
has `*`). Parts you have no right to aren't shown; a **Manage** tab appears when you have any.
- **Events** tab (everyone): the group's calendar, with start/end in your time, kind, who it's
  for and how many are interested. With `group-calendar-manage`, a delete button per event.
- **Group info** (`group-data-manage`): name, description (250 characters), rules, up to three
  links and languages, who can join (anyone / request / invite / closed).
- **Pictures** (`group-data-manage`): change icon or banner from a PNG, JPEG or WebP file
  (picked with kdialog or zenity, sent to VRChat as a PNG).
- **Announcement** (`group-announcement-manage`): post one (it replaces the current one), notify
  members or not, or remove the current one.
- **Posts** (`group-announcement-manage`): new post (members only or public, notify or not);
  delete posts from the Posts tab.
- **New event** (`group-calendar-manage`): title, description, date, start and end in your time
  (an end before the start means the next day), kind, group members or everyone, notify.
- **Roles** (`group-roles-manage`): create, edit (name, description, self-assignable, given on
  join, needs two-factor, permissions) and delete. VRChat's own roles (owner's, default) can't
  be deleted, and the owner's role keeps every permission.
- **Join requests** (`group-members-manage`): accept, reject, or reject and block.
- **Members** tab: a Manage button per member (`group-roles-assign` or `group-members-remove`)
  opens their roles as ticks and a Remove from group button.
Deleting, removing and kicking ask first. After each change the group reloads.

### UI-DET-AVATAR-01
Picture, name, author, release, platforms with performance, tags, ★, Use, JSON.

## 7. Your own settings (UI-OWN)

### UI-OWN-01
Editable from VRC-LC: status and status message, bio, bio links, pronouns, languages, home
world, avatar cloning, booping, show mutual friends, show Discord connections, and (VRChat+) icon,
profile picture and banner where the API allows.
- AC: each field verified against the community API docs before it's built; first real-account
  test of each only after asking; the screen says when the game won't show a change until it
  refreshes (as with status today).

### UI-OWN-02
Change your status and status message from your own profile (click the status line) and from
the status button (dot, name, ▾) on your row in the right panel. Both open the same editor: the four statuses, the
message, Set status, Save as preset, and your presets (click to apply, bin to remove). The
Account page no longer has its own status box.
- AC: an open profile of yourself and your right-panel row show the new status as soon as
  VRChat confirms it.

## 8. Data VRC-LC must add (UI-DATA)

- **UI-DATA-01** Feed records avatar changes and bio changes (pipeline user updates), alongside
  GPS / online / offline / status.
- **UI-DATA-02** Game log records video URLs played and keeps per-instance counts.
- **UI-DATA-03** Mutual friends (count and list) per friend — endpoint to verify; loaded on demand
  ("Load mutual friends"), cached.
- **UI-DATA-04** Per-friend stats: join count, last seen, friended date (from Friend Log / first
  seen), last login, last activity.
- **UI-DATA-05** VRChat's own user notes (read/write) — endpoint to verify.
- **UI-DATA-06** World download sizes per platform — from file metadata; one lookup per world,
  cached; verify.
- **UI-DATA-07** Player moderations (blocks/mutes) — verify.

## 9. Build phases

1. **Shell:** theme tokens, zoom, left menu, right panel, status bar, shared components
   (UI-SHELL, UI-PANEL, UI-BAR, UI-COMP).
2. **Details:** popup/dock with breadcrumb and JSON tree; person, world, group, avatar views
   (UI-DET).
3. **Pages:** Feed, Friends Locations, Game Log, Player List, Search, Favorites + local
   favorites, Social (incl. Bulk Unfriend), Notifications, My Avatars (UI-PAGE, UI-DATA).
4. **Your profile:** UI-DET-SELF, UI-OWN, Activity charts.
5. Full theme customization (last, as agreed).

Each phase ends with offscreen screenshots of every new view, all tests passing, a commit naming
the requirement IDs, an install, and a user check in the real app.

## 9a. Build status

| Phase | Commit | State |
|---|---|---|
| 1 Shell | d7f1fe5 | built |
| 2 Details | 0dc7ce3 | built |
| 3 Pages | 5bd3fd7, 04b7011 | built |
| 4 Your profile | 631bb46 | built |
| 5 Themes | see git log | built (accent, background, corners) |

Round 2 (2026-12-01, from the user's testing): bios via the new profile endpoint;
others' Avatars/Favorite Worlds tabs; window maximizes; Settings/Account split with
folding saved messages; video links (with "open without asking"); newer notifications
(group invites, announcements, events, changes); represented group from profile or
group; clicks ahead of long jobs + short request bursts; screenshot folder sync;
left-menu dots; resizable/movable columns saved per table (with sort and rows per page).

Round 3 (2026-12-02 to 12-12): VR overlay pointer and grabbable wrist panel with one
notification list for desktop and VR; friends joining/leaving your instance alerts; tables
shrink and scroll sideways; read/unread notifications; live-connection watchdog and 10-minute
re-sync; full-size picture viewer; status editor on your profile and the right panel
(release 0.1.0-alpha.2); copy and paste everywhere; right-panel groups reload on group
events; bio links as site icons; JSON tab shows the profile-page response; group admin
(Manage tab, Events tab, member roles and kick); group instances show the group's name.

Not yet tried live by the user: copy/paste menus, bio link icons, group admin (every action
changes the real group; picture upload types and the events list format are guesses), the
group-event reload (the 10-minute re-sync is the backstop).

Known gaps against this spec (next round):
- Unverified against the real API (community docs only): the profile page endpoint
  (GET/PUT /profile/{id}; the format of `languages` is guessed from what VRChat sends),
  newer notifications (GET /notifications, respond, delete, notification-v2 events),
  group representation, mutual friends, VRChat notes,
  favorite limits, group search, player moderations, favorite group rename/visibility,
  profile updates (bio and bio links aren't in the community request schema), others'
  avatars list, world download sizes.

## 10. Open questions

- **Q1.** Friends Locations cards use the person's own profile art (banner) as the background;
  built that way by default to match the reference. Keep, or make it a setting?

## 11. Decisions log

- 2026-11-30 Clean-room interface redesign, from screenshots + notes.
- 2026-11-30 Charts, Tools, Direct Access, dashboards: out for now. Third-party avatar search: out.
- 2026-11-30 Bulk Unfriend: in, with a two-step confirmation.
- 2026-11-30 Local favorites: in, clearly distinguished from VRChat's.
- 2026-11-30 Own-profile settings: fully editable.
- 2026-11-30 Status bar: no Proxy light; hover tooltips only; add overlay, Discord and game-log
  lights; show the playing video URL; zoom setting with shortcuts.
- 2026-11-30 Details: popup by default, setting to dock to a side.
- 2026-11-30 Custom dashboards: deferred (was on the original feature plan's remaining list).
- 2026-12-19 Image uploads (UI-OWN-01 icon, profile picture, banner): deferred. They need VRChat+,
  which the maintainer doesn't have to test with, and setting an uploaded picture isn't in the
  community API docs.
