# Themes use the toolkit theme schema

The live-reload clause is superseded by ADR-0025.

A theme is a gpui-component theme file (its `ThemeSet` JSON schema), and the toolkit's semantic colour tokens are the app's colour vocabulary. The app adds a small namespace only for what the toolkit lacks: the eight-colour speaker palette for group chats and the search-hit highlight. Each app token's default is derived from a toolkit token, so a theme that omits them still works. Code highlighting uses the theme's highlight block. Every theme declares light or dark. Custom themes are files in the data directory, edited from Library › Themes and live-reloaded through the toolkit's theme registry.

A project-specific semantic palette mapped onto toolkit tokens was rejected as a second vocabulary to keep in sync with the one every widget already reads. The 3.x per-component terminal colour slots are not migrated: they named terminal cells that no longer exist.
