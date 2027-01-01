-- KT-2202: where a project publishes its resources, and whether saving one publishes it.
CREATE TABLE project_repository_settings (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    base_folder TEXT NOT NULL DEFAULT 'kronn',
    publish_on_save INTEGER NOT NULL DEFAULT 0
);
