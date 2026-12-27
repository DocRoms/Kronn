-- KT-2695: the ticket a task has in its project's own tracker. The marker is in
-- the ticket's text: it finds a ticket whose creation answer was lost.
CREATE TABLE planning_task_tickets (
    task_id TEXT PRIMARY KEY REFERENCES planning_tasks(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'linked', 'uncertain', 'failed')),
    marker TEXT NOT NULL,
    ticket_key TEXT,
    url TEXT,
    error TEXT,
    updated_at TEXT NOT NULL
);
