# Keyboard reference

Every binding is registered once in `crates/hermes-app/src/shortcuts.rs`, and the `?` palette lists the same rows. This file is checked against the registry by `keyboard_doc_table_matches_registry`; change a binding and this file must change with it. Modal scopes take their keys first while open, so a key may appear in several rows; each row is active only in its own scope.

## Shell

| Id | Action | Keys |
|----|--------|------|
| `nav.chat` | Go to Chat | `Ctrl+1` |
| `nav.sessions` | Go to Sessions | `Ctrl+2` |
| `nav.connect` | Go to Connect | `Ctrl+3` |
| `nav.logs` | Go to Logs | `Ctrl+4` |
| `nav.cron` | Go to Cron | `Ctrl+5` |
| `nav.kanban` | Go to Kanban | `Ctrl+6` |
| `nav.settings` | Go to Settings | `Ctrl+7` |
| `nav.analytics` | Go to Analytics | `Ctrl+8` |
| `shell.screen_next` | Next screen (Ctrl+PgDn also) | `Ctrl+Tab` |
| `shell.screen_prev` | Previous screen (Ctrl+PgUp also) | `Ctrl+Shift+Tab` |
| `app.zoom_in` | Zoom in | `Ctrl+=` |
| `app.zoom_out` | Zoom out | `Ctrl+-` |
| `app.zoom_reset` | Reset zoom to 100% | `Ctrl+0` |
| `app.toggle_rail` | Hide or show the nav rail | `Ctrl+B` |
| `app.settings` | Open settings | `Ctrl+,` |
| `app.refresh` | Refresh this screen | `F5 / Ctrl+R` |
| `app.new_chat` | New chat | `Ctrl+N` |
| `app.open_palette` | Open command palette | `? / F1` |
| `app.quit` | Quit | `Ctrl+Q` |

Desktop notifications have no key; toggle them from the palette.

## Chat

| Id | Action | Keys |
|----|--------|------|
| `chat.focus_composer` | Focus composer | `Ctrl+L` |
| `chat.open_switcher` | Switch session | `Ctrl+K` |
| `chat.model_picker` | Pick the session model | `Alt+M` |
| `chat.reasoning_picker` | Pick the session reasoning level | `Alt+R` |
| `chat.send` | Send message (steers a running turn) | `Shift+Enter` |
| `chat.recall_prev` | Recall previous message (empty composer) | `Up` |
| `chat.recall_next` | Recall next message, or clear back to empty | `Down` |
| `chat.escape` | Interrupt running turn, or leave the composer | `Esc` |
| `chat.interrupt` | Interrupt running turn | `Ctrl+.` |
| `chat.queue` | Queue message (sent when the turn ends) | `Alt+Enter` |
| `chat.page_up` | Transcript: page up | `PgUp` |
| `chat.page_down` | Transcript: page down | `PgDn` |
| `chat.scroll_top` | Transcript: first message | `Ctrl+Home` |
| `chat.scroll_bottom` | Transcript: latest message | `Ctrl+End` |
| `chat.copy_last_agent` | Copy last agent message | `Ctrl+Shift+C` |
| `chat.toggle_blocks` | Expand or collapse all thinking and tool blocks | `Ctrl+O` |
| `chat.transcript_up` | Transcript: focus previous message (transcript focused) | `K / Up` |
| `chat.transcript_down` | Transcript: focus next message (transcript focused) | `J / Down` |
| `chat.transcript_first` | Transcript: focus first message (transcript focused) | `Home` |
| `chat.transcript_last` | Transcript: focus last message (transcript focused) | `End` |
| `chat.transcript_toggle` | Transcript: expand or collapse the focused block | `Enter / Space` |
| `chat.transcript_leave` | Transcript: back to the composer (interrupts a running turn) | `Esc` |
| `chat.transcript_copy` | Transcript: copy the focused message (transcript focused) | `Y` |
| `chat.toggle_processes` | Toggle processes drawer | `Ctrl+Shift+P` |
| `chat.switch_prev` | Previous session in the list | `Alt+Up` |
| `chat.switch_next` | Next session in the list | `Alt+Down` |

## Chat prompt (inline approval or clarify, active while one is pending)

| Id | Action | Keys |
|----|--------|------|
| `chat.prompt_allow_once` | Prompt: allow this command once | `Alt+Y` |
| `chat.prompt_deny` | Prompt: deny | `Alt+N` |
| `chat.prompt_choice_1` | Prompt: choose the 1st option | `Alt+1` |
| `chat.prompt_choice_2` | Prompt: choose the 2nd option | `Alt+2` |
| `chat.prompt_choice_3` | Prompt: choose the 3rd option | `Alt+3` |
| `chat.prompt_choice_4` | Prompt: choose the 4th option | `Alt+4` |
| `chat.prompt_choice_5` | Prompt: choose the 5th option | `Alt+5` |
| `chat.prompt_choice_6` | Prompt: choose the 6th option | `Alt+6` |
| `chat.prompt_choice_7` | Prompt: choose the 7th option | `Alt+7` |
| `chat.prompt_choice_8` | Prompt: choose the 8th option | `Alt+8` |
| `chat.prompt_choice_9` | Prompt: choose the 9th option | `Alt+9` |
| `chat.prompt_focus` | Prompt: move focus into the prompt | `Tab` |
| `chat.prompt_focus_prev` | Prompt: previous question | `Shift+Tab` |
| `chat.prompt_toggle` | Prompt: toggle the focused choice | `Space` |
| `chat.prompt_submit` | Prompt: submit all answers | `Ctrl+Enter` |
| `chat.prompt_escape` | Prompt: leave the answer box | `Esc` |

## Slash popup (type `/` at the start of the composer)

| Id | Action | Keys |
|----|--------|------|
| `chat.slash_next` | Next slash suggestion | `Down` |
| `chat.slash_prev` | Previous slash suggestion | `Up` |
| `chat.slash_accept` | Complete slash suggestion | `Tab` |
| `chat.slash_close` | Dismiss slash suggestions | `Esc` |

## Model and reasoning pickers (while open)

| Id | Action | Keys |
|----|--------|------|
| `chat.picker_up` | Picker: move up | `Up` |
| `chat.picker_down` | Picker: move down | `Down` |
| `chat.picker_commit` | Picker: choose the selected row | `Enter` |
| `chat.picker_cancel` | Picker: close without choosing | `Esc` |

## Kanban

| Id | Action | Keys |
|----|--------|------|
| `kanban.move_left` | Select card to the left | `H / Left` |
| `kanban.move_right` | Select card to the right | `L / Right` |
| `kanban.move_up` | Select card above | `K / Up` |
| `kanban.move_down` | Select card below | `J / Down` |
| `kanban.first` | Select first card in column | `Home` |
| `kanban.last` | Select last card in column | `End` |
| `kanban.open` | Open selected card | `Enter` |
| `kanban.close` | Close task detail (Esc closes the worker view first) | `Esc` |
| `kanban.worker_open` | Open the card's worker session, read-only live view | `W` |
| `kanban.log_open` | Maximize the open task's live worker log (polls while following) | `O` |
| `kanban.log_close` | Leave the maximized worker log; polling stops | `Esc` |
| `kanban.confirm` | Confirm the open task action | `Enter` |
| `kanban.confirm_cancel` | Cancel the open task action | `Esc / Backspace` |
| `kanban.refresh` | Refresh board | `R / F5` |
| `kanban.tab_prev` | Previous board tab | `[` |
| `kanban.tab_next` | Next board tab | `]` |
| `kanban.toggle_column` | Collapse or expand the selected column | `C` |
| `kanban.board_tab_1` | Select board tab 1 | `Alt+1` |
| `kanban.board_tab_2` | Select board tab 2 | `Alt+2` |
| `kanban.board_tab_3` | Select board tab 3 | `Alt+3` |
| `kanban.board_tab_4` | Select board tab 4 (with five or more boards, tabs 1-4 are shown and the "…" tab lists the rest) | `Alt+4` |
| `kanban.board_filter` | Filter the boards (also the "…" tab) | `Alt+F` |
| `kanban.board_filter_commit` | Open the top board match in the filter | `Enter` |
| `kanban.board_filter_cancel` | Close the board filter | `Esc` |
| `kanban.focus_answer` | Answer a blocked task (detail) | `A` |
| `kanban.submit` | Post comment or answer (detail) | `Ctrl+Enter` |
| `kanban.triage` | Move task to triage (detail) | `T` |
| `kanban.ready` | Mark task ready (detail) | `P` |
| `kanban.unblock` | Unblock task (detail) | `U` |
| `kanban.block` | Block task (detail, confirms) | `B` |
| `kanban.complete` | Complete task (detail, asks for a summary) | `D` |
| `kanban.archive` | Archive task (detail, confirms) | `X` |

## Sessions and analytics

| Id | Action | Keys |
|----|--------|------|
| `sessions.focus_search` | Focus session search | `Ctrl+F` |
| `analytics.range_7` | Show last 7 days | `Alt+1` |
| `analytics.range_30` | Show last 30 days | `Alt+2` |
| `analytics.range_90` | Show last 90 days | `Alt+3` |
| `analytics.sort_next` | Sort models by next column | `Alt+S` |
| `analytics.sort_direction` | Reverse model sort direction | `Alt+D` |

## Palette and session switcher (while open)

| Id | Action | Keys |
|----|--------|------|
| `palette.move_up` | Move selection up | `Up` |
| `palette.move_down` | Move selection down | `Down` |
| `palette.commit` | Run selected command | `Enter` |
| `palette.cancel` | Close palette | `Esc` |
| `switcher.move_up` | Switcher: move selection up | `Up` |
| `switcher.move_down` | Switcher: move selection down | `Down` |
| `switcher.commit` | Switcher: open selected session | `Enter` |
| `switcher.cancel` | Switcher: close | `Esc` |
