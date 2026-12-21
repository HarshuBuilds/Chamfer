# Desktop command palette and shortcuts

The desktop app has a command palette (`Ctrl+K` or the top-bar **Palette**
button) that finds UI actions and every agent tool, shows why an entry is
disabled, and copies the equivalent CLI and MCP calls.

## Using the palette

- Press `Ctrl+K` (or click **Palette**) to open it. The search box takes focus;
  `Ctrl+K` toggles it closed again, even with no project open.
- Type to filter. Matching is case-insensitive; every token must match the
  title, id, category, or description. Results rank title-exact, title-prefix,
  title-contains, id, then description matches.
- `ArrowDown` / `ArrowUp` move the selection, `Enter` runs it, `Esc` closes the
  palette. Clicking a title runs it too.
- The first eight entries are UI actions (`ui:*`) that submit the same ops and
  arguments as the desktop controls: **Undo**, **Redo**, **Split at playhead**,
  **Ripple trim in to playhead**, **Ripple trim out to playhead**,
  **Ripple delete selection**, **Save**, and **Export MP4**.
- The remaining entries are every tool in `TOOL_NAMES` (`tool:<name>`), with
  its descriptor and empty `{}` arguments. Use the copied CLI/MCP call when a
  tool needs arguments.

### Disabled reasons

An entry is greyed out with a reason instead of failing silently:

| Reason | Meaning |
|---|---|
| `Open a project first` | No project bundle is open. |
| `actor '...' has been revoked by the kill switch` | The human actor is revoked; every entry is disabled. |
| `mode read_only allows read tools only (tool '...')` | Read-only mode blocks write, render, analysis, media, and admin tools plus the UI actions backed by them (Undo, Split, trims, Delete, Export). Redo and Save stay available as local UI actions. |
| `Nothing to undo` / `Nothing to redo` | The undo/redo stack is empty. |
| `Playhead is not inside a clip` | Split has no clip under the playhead. |
| `Select a clip first` | Ripple trim or delete has no primary selection. |
| `Nothing to trim at the playhead` | The selected clip cannot be trimmed to the playhead. |
| `Nothing to delete` | The selection has no existing clip to remove. |
| `Set an export path first` | Export has no output path. |

Tool entries also surface the actor's scope errors (for example a missing
write/render scope) and the same permission mode messages used by MCP, HTTP,
and the CLI. Running a disabled entry records `Disabled: <reason>` in the
palette footer and changes nothing.

### Copy as CLI / Copy MCP

After an entry with a tool equivalent runs, the footer shows the result and
enables **Copy CLI** and **Copy MCP**:

- **Copy CLI** copies
  `chamfer tool call "<bundle>" <tool> --args '<compact json>' --actor <name> --mode <mode>`.
- **Copy MCP** copies the JSON-RPC 2.0 request
  `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":<tool>,"arguments":<json>}}`.

For example, running **Split at playhead** copies an `op_apply` call whose
`ops` array and `base_revision` match the split the UI just submitted. **Redo**
and **Save** have no tool equivalent (`No CLI/MCP tool equivalent`), so the
copy buttons stay disabled after they run.

## Persistent shortcut map

Desktop shortcuts live in `<config_dir>/shortcuts.json`. The config directory
is `CHAMFER_CONFIG_DIR` if set, otherwise `%LOCALAPPDATA%\Chamfer` on Windows
and `~/.chamfer` on other systems.

```json
{
  "version": 1,
  "shortcuts": {
    "command_palette": "Ctrl+K",
    "split_at_playhead": "S",
    "undo": "Ctrl+Z"
  }
}
```

- Chords are `<Modifiers>+<Key>`, for example `Ctrl+Shift+Z`, `Shift+Left`, `S`,
  `Space`, `Delete`, `F1`. Modifiers may be `Ctrl` (also `Control`, `Cmd`,
  `Command`), `Shift`, and `Alt` (`Option`); matching requires the exact
  modifier state. `Ctrl` matches both Windows/Linux Ctrl and macOS Command.
- The file is written atomically (temporary file plus rename) and stores the
  canonical chord for every action, including defaults. Delete the file to
  return to defaults.
- Missing, corrupt, or wrong-version files fall back to defaults. Unknown
  actions, unparsable chords, and chords that conflict with another action's
  row are ignored individually, so the remaining valid bindings still load.
  Duplicate chords inside a file fall back to the default for the later row.
- Rebinding rejects unknown actions, invalid chords, and chords already bound
  to another action.
- The **?** shortcut help window reads the current bindings, so it always shows
  the rebound chords.

### Default shortcuts

| Action | Default |
|---|---|
| Command palette | `Ctrl+K` |
| Play / pause | `Space` |
| Shuttle reverse / pause / forward | `J` / `K` / `L` |
| Step 1 frame back / forward | `Left` / `Right` |
| Step 10 frames back / forward | `Shift+Left` / `Shift+Right` |
| Mark loop in / out | `I` / `O` |
| Split at playhead | `S` |
| Ripple trim in / out to playhead | `Q` / `W` |
| Selection tool | `V` |
| Ripple delete selection | `Delete` (also `Backspace`) |
| Undo | `Ctrl+Z` |
| Redo | `Ctrl+Shift+Z` (also `Ctrl+Y`) |
| Save | `Ctrl+S` |
| Export MP4 | `Ctrl+E` |

`Ctrl+K` works with no project open and while a text field has focus; every
other shortcut requires an open project, a closed palette, and no focused text
input. Holding a shortcut key does not repeat it.
