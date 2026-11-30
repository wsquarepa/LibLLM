# The app loads and watches theme files itself

Supersedes the clause of ADR-0015 that custom themes are "live-reloaded through the toolkit's theme registry". The rest of ADR-0015 stands.

Custom themes are files in `<data_dir>/themes/`, one `ThemeSet` holding one theme per file, identified by the theme's `name`, which is unique case-insensitively. They are the one authored kind kept outside the encrypted database. The app reads, checks and watches that directory itself and installs a fully resolved theme on the toolkit's `Theme` global. The toolkit's `ThemeRegistry` keeps only the toolkit defaults; neither the built-in Light and Dark nor any custom theme is registered there.

A custom theme inherits from the built-in of its declared mode only the settings that are not colours (fonts, radii, shadow, the highlight block). Colours it omits stay unset so the toolkit derives them from the theme's own base colours. Copying the built-in's full colour JSON, as the v4-core overlay did, was rejected because it pins every derived colour, so a changed `background` would leave popovers and lists at the default.

The registry's own watcher (`ThemeRegistry::watch_dir`) was rejected on evidence from gpui-component 0.11:

- its reload clears every theme not in the watched directory, losing themes added with `load_themes_from_str`, which is how the built-ins were registered;
- it skips an unparseable file with only a log line, and the toolkit turns an unparseable colour into the default without a word, which repeats the 3.x silent-ignore defect;
- names are first-wins and `load_themes_from_str` never replaces one, so a changed theme updates only through a full directory reload;
- `Theme::apply_config` changes fonts, radii, shadow and highlight only when the theme sets them, so an unresolved theme looks different depending on the theme shown before it.

The toolkit is a pinned third-party crate (ADR-0006), so fixing the registry upstream is not available. Strict checking in the app instead makes a whole theme invalid with a reason naming the file, key and value, shown in the Library and in a sticky toast, while the window falls back to a built-in without rewriting the config.

## Consequences

- Backups snapshot only the database, so they do not cover themes; sharing goes through Library export and import.
- Names, not UUIDs, identify themes: only `config.toml` refers to a theme, and a rename updates those references on save.
- App-only colours live under the `adamantine.` prefix inside `"colors"` and are read from the raw JSON, because the toolkit's colour struct drops unknown keys.
