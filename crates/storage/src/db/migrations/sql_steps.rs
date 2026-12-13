//! The SQL-only migrations: each is one batch of statements, run by the `MIGRATIONS` table.

/// v1: initial schema (sessions, messages, characters, worldbooks, prompts, personas).
pub(super) const V1: &str = "CREATE TABLE sessions (
                id TEXT PRIMARY KEY NOT NULL,
                display_name TEXT,
                model TEXT,
                template TEXT,
                system_prompt TEXT,
                character TEXT,
                persona TEXT,
                head_id INTEGER,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE session_worldbooks (
                session_id TEXT NOT NULL,
                worldbook_slug TEXT NOT NULL,
                PRIMARY KEY (session_id, worldbook_slug),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE TABLE messages (
                id INTEGER NOT NULL,
                session_id TEXT NOT NULL,
                parent_id INTEGER,
                preferred_child_id INTEGER,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                timestamp TEXT NOT NULL,
                PRIMARY KEY (session_id, id),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE INDEX idx_messages_session ON messages(session_id);

            CREATE TABLE characters (
                slug TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                description TEXT,
                personality TEXT,
                scenario TEXT,
                first_mes TEXT,
                mes_example TEXT,
                system_prompt TEXT,
                post_history_instructions TEXT,
                alternate_greetings TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE worldbooks (
                slug TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                entries TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE system_prompts (
                slug TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                content TEXT NOT NULL,
                builtin INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE personas (
                slug TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                persona TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );";

/// v2: `file_summaries` cache for per-session LLM summaries of attached files.
pub(super) const V2: &str = "CREATE TABLE file_summaries (
                session_id   TEXT NOT NULL,
                content_hash TEXT NOT NULL,
                basename     TEXT NOT NULL,
                summary      TEXT NOT NULL DEFAULT '',
                status       TEXT NOT NULL,
                created_at   TEXT NOT NULL,
                updated_at   TEXT NOT NULL,
                PRIMARY KEY (session_id, content_hash),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE INDEX idx_file_summaries_status ON file_summaries(status);";

/// v3: add optional assistant thought-duration metadata to messages.
pub(super) const V3: &str = "ALTER TABLE messages
             ADD COLUMN thought_seconds INTEGER;";

/// v4: Adds the dismissed_template_prompts KV table for auto-template-detection.
pub(super) const V4: &str = "CREATE TABLE dismissed_template_prompts (
                template_hash TEXT PRIMARY KEY,
                dismissed_at INTEGER NOT NULL
            );";

/// v5: Adds session_characters table and group-chat columns on sessions/messages.
pub(super) const V5: &str = "ALTER TABLE sessions ADD COLUMN chat_policy TEXT NOT NULL DEFAULT 'round_robin';
             ALTER TABLE sessions ADD COLUMN card_assembly TEXT NOT NULL DEFAULT 'join_cards';

             CREATE TABLE session_characters (
                 session_id     TEXT NOT NULL,
                 slug           TEXT NOT NULL,
                 attach_index   INTEGER NOT NULL,
                 talkativeness  REAL NOT NULL DEFAULT 0.5,
                 action_points  REAL NOT NULL DEFAULT 0.0,
                 PRIMARY KEY (session_id, slug),
                 FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
             );
             CREATE INDEX idx_session_characters_session
                 ON session_characters(session_id, attach_index);

             ALTER TABLE messages ADD COLUMN speaker_slug TEXT;
             ALTER TABLE messages ADD COLUMN pre_turn_action_points TEXT;

             INSERT INTO session_characters (session_id, slug, attach_index, talkativeness, action_points)
             SELECT id, character, 0, 1.0, 0.0
             FROM sessions
             WHERE character IS NOT NULL;";

/// v8: Reset `session_characters.action_points` for the HSR-style action-value engine.
///
/// Prior to v8, `action_points` was AP under a threshold-and-cost model: high values
/// meant "ready to act". Starting in v8 the same column stores Honkai-Star-Rail-style
/// action *values* where low (and zero) means "ready to act". Carrying old AP numbers
/// into the new engine would freeze high-AP characters at the back of the queue
/// indefinitely, so we zero them out on upgrade. Talkativeness values are unchanged.
pub(super) const V8: &str = "UPDATE session_characters SET action_points = 0;";

/// v10: Rebuild dismissed_template_prompts with NOT NULL on the TEXT PRIMARY KEY.
///
/// SQLite TEXT PRIMARY KEY without explicit NOT NULL permits NULL values, which
/// breaks the intended key-value semantics. The table-rebuild idiom is the only
/// way to add a NOT NULL constraint to an existing column in SQLite.
pub(super) const V10: &str = "CREATE TABLE dismissed_template_prompts_new (
                template_hash TEXT PRIMARY KEY NOT NULL,
                dismissed_at  INTEGER NOT NULL
            );

            INSERT INTO dismissed_template_prompts_new (template_hash, dismissed_at)
            SELECT template_hash, dismissed_at
            FROM dismissed_template_prompts
            WHERE template_hash IS NOT NULL;

            DROP TABLE dismissed_template_prompts;

            ALTER TABLE dismissed_template_prompts_new
                RENAME TO dismissed_template_prompts;";

/// v13: optional card creator notes and PNG pictures for characters and personas. The key comes
/// before the BLOB so an index lookup can read it before any picture overflow pages.
pub(super) const V13: &str = "ALTER TABLE characters ADD COLUMN creator_notes TEXT;
         ALTER TABLE characters ADD COLUMN picture_key TEXT;
         ALTER TABLE characters ADD COLUMN picture_png BLOB;
         ALTER TABLE personas ADD COLUMN picture_png BLOB;";

/// v24 drops `sessions.template`, an instruct preset name that no prompt read: instruct presets are
/// global, not linked from sessions (ADR-0029).
pub(super) const V24: &str = "ALTER TABLE sessions DROP COLUMN template;";
