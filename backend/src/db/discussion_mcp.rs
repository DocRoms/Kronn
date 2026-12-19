//! Codex exec cannot pause for approval. Bind a human decision to one
//! discussion, one tool and the exact project launch that advertised it.

use anyhow::Result;
use rusqlite::{params, Connection};

pub const PREFIX: &str = "kronn-mcp-";
pub const ALLOW: &str = "allow-mcp-discussion";
pub const DENY: &str = "deny";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tool {
    pub server: String,
    pub tool: String,
    pub fingerprint: String,
}

pub struct Request {
    pub key: String,
    pub tool: Tool,
}

impl Request {
    pub fn new(tool: Tool) -> Self {
        Self {
            key: format!("{PREFIX}{}", uuid::Uuid::new_v4()),
            tool,
        }
    }

    pub fn markdown(&self, language: &str) -> String {
        let name = format!("{} · {}", self.tool.server, self.tool.tool);
        let (question, context, allow, deny) = match language {
            "fr" => (format!("Autoriser {name} ?"), "Codex pourra utiliser cet outil dans cette discussion, quels que soient ses paramètres. Après votre accord, Codex reprendra au prochain tour.", "Autoriser pour cette discussion", "Refuser"),
            "es" => (format!("¿Permitir {name}?"), "Codex podrá usar esta herramienta con cualquier parámetro en esta conversación. Si aceptas, Codex continuará en el siguiente turno.", "Permitir en esta conversación", "Rechazar"),
            "zh" => (format!("允许使用 {name} 吗？"), "Codex 可以在本次讨论中使用任意参数调用此工具。允许后，Codex 将在下一轮继续。", "在本次讨论中允许", "拒绝"),
            _ => (format!("Allow {name}?"), "Codex can use this tool with any arguments in this discussion. After approval, Codex will resume on the next turn.", "Allow for this discussion", "Decline"),
        };
        let card = serde_json::json!({
            "version": 1, "key": self.key, "question": question, "context": context,
            "options": [{"id": ALLOW, "label": allow}, {"id": DENY, "label": deny}],
        });
        format!("\n\n```kronn-question\n{card}\n```")
    }

    pub fn record(&self, conn: &Connection, discussion: &str, message: &str) -> Result<()> {
        conn.execute(
            "INSERT INTO discussion_mcp_requests
             (discussion_id, question_key, source_message_id, server, tool, fingerprint)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                discussion,
                self.key,
                message,
                self.tool.server,
                self.tool.tool,
                self.tool.fingerprint
            ],
        )?;
        Ok(())
    }
}

pub fn recorded(conn: &Connection, discussion: &str, message: &str, key: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM discussion_mcp_requests WHERE discussion_id=?1
         AND source_message_id=?2 AND question_key=?3)",
        params![discussion, message, key],
        |row| row.get(0),
    )?)
}

/// Called inside the answer savepoint, before the next turn is dispatched.
pub fn approve(
    conn: &Connection,
    discussion: &str,
    message: &str,
    key: &str,
    author: &str,
) -> Result<()> {
    anyhow::ensure!(conn.execute(
        "UPDATE discussion_mcp_requests SET approved_by=?4, approved_at=?5
         WHERE discussion_id=?1 AND source_message_id=?2 AND question_key=?3 AND approved_at IS NULL",
        params![discussion, message, key, author, chrono::Utc::now().to_rfc3339()],
    )? == 1, "MCP request does not match the answer");
    Ok(())
}

#[derive(Default)]
pub struct Permissions {
    pub approved: Vec<Tool>,
    pub pending: Vec<Tool>,
}

pub fn permissions(conn: &Connection, discussion: &str) -> Result<Permissions> {
    let mut stmt = conn.prepare(
        "SELECT r.server, r.tool, r.fingerprint, r.approved_at IS NOT NULL
         FROM discussion_mcp_requests r LEFT JOIN discussion_questions q
         ON q.discussion_id=r.discussion_id AND q.question_key=r.question_key
         AND q.source_message_id=r.source_message_id
         WHERE r.discussion_id=?1 AND (r.approved_at IS NOT NULL OR q.state='pending')",
    )?;
    let mut rows = stmt.query([discussion])?;
    let mut out = Permissions::default();
    while let Some(row) = rows.next()? {
        let tool = Tool {
            server: row.get(0)?,
            tool: row.get(1)?,
            fingerprint: row.get(2)?,
        };
        if row.get::<_, bool>(3)? {
            out.approved.push(tool);
        } else {
            out.pending.push(tool);
        }
    }
    Ok(out)
}
