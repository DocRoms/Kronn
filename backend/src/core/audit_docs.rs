//! KT-2734 — the documentation folder an audit step writes below Full access.
//!
//! An audit writes its documentation and nothing else, so its launch opens that
//! one folder of a project it otherwise only reads. The folder is pinned when the
//! run starts and checked again before each launch: a link, or a folder put in its
//! place, would lead the writes elsewhere.

use std::path::{Component, Path, PathBuf};

use crate::core::task_worker_sandbox::real_path;

/// What a later program loads as code, configuration or a repository: closed at
/// any depth of the documentation. `AGENTS.md` is not one of them: it is what an
/// audit writes.
pub const CLOSED_NAMES: &[&str] = &[
    ".git",
    ".envrc",
    ".vscode",
    ".husky",
    ".githooks",
    ".lefthook",
    ".lefthook.yml",
    "lefthook.yml",
    "lefthook.yaml",
    "lefthook-local.yml",
    "CLAUDE.md",
    "GEMINI.md",
    ".cursorrules",
    ".cursor",
    ".windsurfrules",
    ".clinerules",
    ".kiro",
    ".vibe",
    ".claude",
    ".codex",
    ".gemini",
    ".opencode",
    ".mcp.json",
    "opencode.json",
    "opencode.jsonc",
    ".kronn",
    "node_modules",
];

/// Kronn's own records at the top of the folder.
pub const STATE_FILES: &[&str] = &[".kronn.json", ".kronn-audit-run.json", "provenance.json"];

/// A documentation folder past this many entries is refused, not half checked.
const MAX_ENTRIES: usize = 100_000;

/// Why a step does not get its folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A link, a missing folder, the project itself or a reserved name.
    NotAPlainFolder,
    /// Not the folder the run started with.
    Replaced,
    /// It lies in another project registered in Kronn.
    OtherProject,
    TooLarge,
    /// An entry of it could not be read: what it is stays unknown.
    Unreadable,
    /// A file `bwrap` must close is not there, so the agent could create it.
    NotClosable,
    /// No system sandbox holds the launch to that folder.
    NotHeld,
}

impl Refusal {
    /// In the saved UI language: the step shows it as its failure.
    pub fn message(self) -> String {
        self.message_in(&crate::core::saved_language::saved_ui_language())
    }

    pub fn message_in(self, language: &str) -> String {
        let text = match (self, language) {
            (Self::NotAPlainFolder, "fr") => "refusé : le dossier de documentation du projet n'est pas un dossier ordinaire du projet (c'est un lien, il ne peut pas être créé ou son nom est réservé), donc l'agent ne peut pas y écrire sans « Accès complet »",
            (Self::NotAPlainFolder, "es") => "rechazado: la carpeta de documentación del proyecto no es una carpeta normal del proyecto (es un enlace, no se puede crear o su nombre está reservado), así que el agente no puede escribir en ella sin « Acceso completo »",
            (Self::NotAPlainFolder, "zh") => "已拒绝：项目的文档文件夹不是项目内的普通文件夹（它是链接、无法创建或名称被保留），因此代理在没有「完全访问」时无法写入",
            (Self::NotAPlainFolder, _) => "refused: the project's documentation folder is not a plain folder of the project (it is a link, it cannot be created or its name is reserved), so the agent cannot write in it below Full access",
            (Self::Replaced, "fr") => "refusé : le dossier de documentation du projet a été remplacé pendant l'audit. Relancez l'audit",
            (Self::Replaced, "es") => "rechazado: la carpeta de documentación del proyecto fue reemplazada durante la auditoría. Vuelva a lanzar la auditoría",
            (Self::Replaced, "zh") => "已拒绝：项目的文档文件夹在审计期间被替换。请重新启动审计",
            (Self::Replaced, _) => "refused: the project's documentation folder was replaced during the audit. Launch the audit again",
            (Self::OtherProject, "fr") => "refusé : le dossier de documentation se trouve dans un autre projet enregistré dans Kronn",
            (Self::OtherProject, "es") => "rechazado: la carpeta de documentación está dentro de otro proyecto registrado en Kronn",
            (Self::OtherProject, "zh") => "已拒绝：文档文件夹位于 Kronn 中注册的另一个项目内",
            (Self::OtherProject, _) => "refused: the documentation folder lies in another project registered in Kronn",
            (Self::TooLarge, "fr") => "refusé : le dossier de documentation contient trop de fichiers pour être vérifié avant le lancement",
            (Self::TooLarge, "es") => "rechazado: la carpeta de documentación contiene demasiados archivos para comprobarla antes del lanzamiento",
            (Self::TooLarge, "zh") => "已拒绝：文档文件夹包含的文件过多，无法在启动前检查",
            (Self::TooLarge, _) => "refused: the documentation folder holds too many files to be checked before the launch",
            (Self::Unreadable, "fr") => "refusé : un élément du dossier de documentation n'a pas pu être lu, donc Kronn ne peut pas vérifier ce que l'agent y ouvrirait",
            (Self::Unreadable, "es") => "rechazado: no se pudo leer un elemento de la carpeta de documentación, así que Kronn no puede comprobar qué abriría el agente en ella",
            (Self::Unreadable, "zh") => "已拒绝：文档文件夹中有条目无法读取，因此 Kronn 无法确认代理会在其中打开什么",
            (Self::Unreadable, _) => "refused: an entry of the documentation folder could not be read, so Kronn cannot check what the agent would open there",
            (Self::NotClosable, "fr") => "refusé : un fichier d'état de Kronn manque dans le dossier de documentation, et le bac à sable ne peut pas empêcher l'agent de le créer. Relancez l'audit",
            (Self::NotClosable, "es") => "rechazado: falta un archivo de estado de Kronn en la carpeta de documentación, y el sandbox no puede impedir que el agente lo cree. Vuelva a lanzar la auditoría",
            (Self::NotClosable, "zh") => "已拒绝：文档文件夹中缺少 Kronn 的状态文件，沙箱无法阻止代理创建它。请重新启动审计",
            (Self::NotClosable, _) => "refused: a Kronn state file is missing from the documentation folder, and the sandbox cannot keep the agent from creating it. Launch the audit again",
            (Self::NotHeld, "fr") => "refusé : sans bac à sable système sur cette machine, Kronn ne peut pas limiter l'agent au dossier de documentation. Choisissez un autre agent, ou « Accès complet » dans Réglages",
            (Self::NotHeld, "es") => "rechazado: sin un sandbox del sistema en esta máquina, Kronn no puede limitar el agente a la carpeta de documentación. Elija otro agente, o « Acceso completo » en Ajustes",
            (Self::NotHeld, "zh") => "已拒绝：此计算机没有系统沙箱，Kronn 无法将代理限制在文档文件夹内。请选择其他代理，或在设置中选择「完全访问」",
            (Self::NotHeld, _) => "refused: with no system sandbox on this machine, Kronn cannot hold the agent to the documentation folder. Choose another agent, or Full access in Settings",
        };
        text.to_string()
    }
}

/// The folder as the run started with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditDocs {
    project: PathBuf,
    dir: PathBuf,
    key: FolderKey,
}

/// What a launch opens and closes there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditDocsRoots {
    pub dir: PathBuf,
    /// Inside `dir`, never written.
    pub closed: Vec<PathBuf>,
}

type FolderKey = (u64, u64);

#[cfg(unix)]
fn folder_key(dir: &Path) -> Option<FolderKey> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(dir).ok()?;
    meta.is_dir().then(|| (meta.dev(), meta.ino()))
}

/// No inode is read here: the creation time tells a replaced folder.
#[cfg(not(unix))]
fn folder_key(dir: &Path) -> Option<FolderKey> {
    let meta = std::fs::symlink_metadata(dir)
        .ok()
        .filter(|meta| meta.is_dir())?;
    let made = meta
        .created()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some((made.as_secs(), u64::from(made.subsec_nanos())))
}

/// A link is closed by its own name alone: the document it leads to stays open
/// (`CLAUDE.md` -> `AGENTS.md`), and a sandbox refuses a write that leaves the folder.
pub fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

fn closed_name(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        CLOSED_NAMES
            .iter()
            .any(|closed| closed.eq_ignore_ascii_case(name))
    })
}

impl AuditDocs {
    /// `rel` below `project`, each part of it an ordinary folder. Created when it is
    /// not there: a single audit may be the first to document the project.
    pub fn pin(project: &Path, rel: &str) -> Result<Self, Refusal> {
        let refused = Refusal::NotAPlainFolder;
        let project = project.canonicalize().map_err(|_| refused)?;
        let parts = Path::new(rel);
        let plain = parts
            .components()
            .all(|part| matches!(part, Component::Normal(name) if !closed_name(name)));
        let given = project.join(parts);
        if !plain || crate::core::fs_guard::guarded_create_dir_all(&project, &given).is_err() {
            return Err(refused);
        }
        let key = folder_key(&given).ok_or(refused)?;
        // As the disk spells it: a sandbox rule matches that name.
        let dir = given.canonicalize().map_err(|_| refused)?;
        if dir == project || !dir.starts_with(&project) {
            return Err(refused);
        }
        Ok(Self { project, dir, key })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Still the folder of [`Self::pin`], and what the launch keeps closed in it.
    /// `registered`: the projects Kronn knows, one inside the folder included.
    pub fn roots(&self, registered: &[PathBuf]) -> Result<AuditDocsRoots, Refusal> {
        if crate::core::fs_guard::assert_contained_no_symlink(&self.project, &self.dir).is_err()
            || folder_key(&self.dir) != Some(self.key)
        {
            return Err(Refusal::Replaced);
        }
        let mut closed: Vec<PathBuf> = STATE_FILES.iter().map(|name| self.dir.join(name)).collect();
        for path in registered.iter().map(|path| real_path(path)) {
            if path == self.dir || (self.dir.starts_with(&path) && !self.project.starts_with(&path))
            {
                return Err(Refusal::OtherProject);
            }
            if path.starts_with(&self.dir) {
                closed.push(path);
            }
        }
        self.scan(&mut closed)?;
        closed.sort();
        closed.dedup();
        Ok(AuditDocsRoots {
            dir: self.dir.clone(),
            closed,
        })
    }

    /// The closed names and the secret files already there. A folder that cannot be listed is closed.
    fn scan(&self, closed: &mut Vec<PathBuf>) -> Result<(), Refusal> {
        let mut seen = 0;
        let mut todo = vec![self.dir.clone()];
        while let Some(dir) = todo.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                closed.push(dir);
                continue;
            };
            for entry in entries {
                let entry = entry.map_err(|_| Refusal::Unreadable)?;
                seen += 1;
                if seen > MAX_ENTRIES {
                    return Err(Refusal::TooLarge);
                }
                let name = entry.file_name();
                if closed_name(&name) || crate::acp::secret_files::is_secret_file(Path::new(&name))
                {
                    closed.push(entry.path());
                    continue;
                }
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => todo.push(entry.path()),
                    Ok(_) => {}
                    // Gone since the listing: nothing to open.
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err(Refusal::Unreadable),
                }
            }
        }
        Ok(())
    }
}

/// [`CLOSED_NAMES`] at any depth below `escaped`, one Seatbelt pattern each (it
/// refuses a long one): a name created during the turn is closed too, whatever its case.
pub fn seatbelt_closed_patterns(escaped: &str) -> impl Iterator<Item = String> + '_ {
    CLOSED_NAMES.iter().map(move |name| {
        let name: String = name
            .chars()
            .map(|c| match c {
                '.' => "\\.".to_string(),
                c if c.is_ascii_alphabetic() => {
                    format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase())
                }
                c => c.to_string(),
            })
            .collect();
        format!("^{escaped}/(.+/)?{name}(/.*)?$")
    })
}

#[cfg(test)]
#[path = "audit_docs_tests.rs"]
mod audit_docs_tests;
